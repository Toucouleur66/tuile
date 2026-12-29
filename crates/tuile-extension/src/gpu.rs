// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The renderers' side of the passes (feature `wgpu`): what a renderer
//! builds of a registry's passes — one bind group for all of them, the WGSL
//! they are assembled with, their values every frame — so that the viewer and
//! the film run one pass the same way. A host never turns this on: it writes
//! its extension against the contract alone, and the renderer it links
//! brings this.
//!
//! The group a renderer gives the passes holds, in this order: `tuile_frame`
//! at binding 0; the renderer's own bindings, from 1 (what it hands its
//! wrapper, such as the depth a distance is read from); then each pass's
//! uniform, textures and samplers, as [`crate::wgsl::bound`] lists them.

use std::collections::BTreeMap;

use crate::wgsl::{self, Bound, Drawn, FrameUniform};
use crate::{
    BakedRows, Clock, FrameContext, FrameOut, GeometryOut, Light, Lit, Manifest, Params, PassDecl,
    Readiness, Refusal, Registry, Rows, TextureDecl, TextureFormat, TextureSize, UniformLayout,
    UniformValues, UniformWriter, View, Wrap,
};

/// A use not ready for a frame: its identifier, and its sentence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub id: String,
    pub why: &'static str,
}

/// What every pass is told of a frame, beside its own parameters and rows.
#[derive(Clone, Copy)]
pub struct PassFrame<'a> {
    pub clock: Clock,
    /// The frame's camera; of a pair of eyes, the one between them.
    pub camera: &'a View,
    pub eyes: Option<&'a [View; 2]>,
    pub light: Light,
    /// The light as the CPU knows it, handed to `tuile_frame`.
    pub lit: Lit,
    pub quality: f32,
    /// A host's live rows, for a viewer; `None` reads the rows baked with
    /// each use, as a film does.
    pub rows: Option<&'a dyn Rows>,
}

/// The passes of a registry, on one device.
pub struct Passes {
    group: u32,
    visibility: wgpu::ShaderStages,
    /// The renderer's own entries, bindings 1 and on.
    own: Vec<wgpu::BindGroupLayoutEntry>,
    layout: Option<wgpu::BindGroupLayout>,
    frame: Option<wgpu::Buffer>,
    passes: Vec<OnePass>,
}

struct OnePass {
    manifest: Manifest,
    params: Params,
    rows: Option<BakedRows>,
    instance: Box<dyn crate::Instance>,
    layout: UniformLayout,
    uniform: Option<wgpu::Buffer>,
    textures: Vec<(wgpu::TextureView, wgpu::Sampler)>,
    /// Its first binding in the group.
    first: u32,
    /// What it wrote the last frame it was ready for: `None` until it has
    /// been, and then it is not drawn.
    values: Option<UniformValues>,
}

impl OnePass {
    fn pass(&self) -> &PassDecl {
        self.manifest.pass.as_ref().expect("a use with a pass")
    }
}

impl Passes {
    /// No pass: what a renderer holds until a host gives it some.
    pub fn none(group: u32, visibility: wgpu::ShaderStages) -> Self {
        Self {
            group,
            visibility,
            own: Vec::new(),
            layout: None,
            frame: None,
            passes: Vec::new(),
        }
    }

    /// The passes of `registry`, in its order, at `group`, the renderer's
    /// own entries `own` at bindings 1 and on. Each is held to the shader
    /// profile (`crate::check`), its instance made and its textures filled
    /// and uploaded here; what fails is refused, naming the extension.
    ///
    /// A use that contributes shapes is refused unless the renderer
    /// `draws_shapes` itself, beside these passes (a film does, through its
    /// overlays): nothing a scene asks for is dropped in silence.
    pub fn of(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        registry: &Registry,
        group: u32,
        visibility: wgpu::ShaderStages,
        own: Vec<wgpu::BindGroupLayoutEntry>,
        draws_shapes: bool,
    ) -> Result<Self, Refusal> {
        let mut first = 1 + own.len() as u32;
        let mut passes = Vec::new();
        for held in registry.uses() {
            let manifest = held.manifest();
            if manifest.geometry && !draws_shapes {
                return Err(Refusal(format!(
                    "extension `{}`: it contributes shapes, and this renderer draws no extension's shapes yet",
                    manifest.id
                )));
            }
            let Some(pass) = &manifest.pass else {
                continue;
            };
            crate::check::check(manifest)?;
            let (instance, textures) = held.instance()?;
            let named = |why: Refusal| Refusal(format!("extension `{}`: {why}", manifest.id));
            let layout = UniformLayout::of(&pass.uniform).map_err(named)?;
            let uniform = (layout.bytes() > 0).then(|| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(&format!("{} uniform", manifest.id)),
                    size: u64::from(layout.bytes()),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            });
            let textures = pass
                .textures
                .iter()
                .map(|decl| texture(device, queue, &manifest.id, decl, textures.get(&decl.name)))
                .collect();
            let bound = wgsl::bound(pass).len() as u32;
            passes.push(OnePass {
                manifest: manifest.clone(),
                params: held.used().with.clone(),
                rows: held.rows().cloned(),
                instance,
                layout,
                uniform,
                textures,
                first,
                values: None,
            });
            first += bound;
        }
        if passes.is_empty() {
            return Ok(Self {
                own,
                ..Self::none(group, visibility)
            });
        }
        let frame = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("tuile frame of the passes"),
            size: u64::from(FrameUniform::BYTES),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut entries = vec![uniform_entry(0, visibility)];
        entries.extend(own.iter().cloned());
        for one in &passes {
            for (binding, bound) in (one.first..).zip(wgsl::bound(one.pass())) {
                entries.push(match bound {
                    Bound::Uniform(_) => uniform_entry(binding, visibility),
                    Bound::Texture(i) => wgpu::BindGroupLayoutEntry {
                        binding,
                        visibility,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: match one.pass().textures[i].size {
                                TextureSize::D2(_) => wgpu::TextureViewDimension::D2,
                                TextureSize::D3(_) => wgpu::TextureViewDimension::D3,
                            },
                            multisampled: false,
                        },
                        count: None,
                    },
                    Bound::Sampler(_) => wgpu::BindGroupLayoutEntry {
                        binding,
                        visibility,
                        ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                        count: None,
                    },
                });
            }
        }
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tuile passes"),
            entries: &entries,
        });
        Ok(Self {
            group,
            visibility,
            own,
            layout: Some(layout),
            frame: Some(frame),
            passes,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.passes.is_empty()
    }

    pub fn len(&self) -> usize {
        self.passes.len()
    }

    pub fn group(&self) -> u32 {
        self.group
    }

    pub fn visibility(&self) -> wgpu::ShaderStages {
        self.visibility
    }

    /// The renderer's own entries it was built with.
    pub fn own(&self) -> &[wgpu::BindGroupLayoutEntry] {
        &self.own
    }

    /// The group's layout; `None` without a pass.
    pub fn layout(&self) -> Option<&wgpu::BindGroupLayout> {
        self.layout.as_ref()
    }

    /// Whether pass `i` reads the distance.
    pub fn reads_distance(&self, i: usize) -> bool {
        self.passes[i].pass().distance
    }

    /// The identifier of the extension pass `i` is a use of.
    pub fn id(&self, i: usize) -> &str {
        &self.passes[i].manifest.id
    }

    /// Whether pass `i` has been ready for a frame, and so is drawn.
    pub fn drawn(&self, i: usize) -> bool {
        self.passes[i].values.is_some()
    }

    /// The WGSL of every pass: the prelude, then each pass's declarations
    /// and its own source. Empty without a pass. The renderer's wrapper
    /// sets `tuile_frame = tuile_frame_of_eye;` before it calls them.
    pub fn wgsl(&self) -> String {
        if self.passes.is_empty() {
            return String::new();
        }
        let mut out = wgsl::prelude(self.group, 0);
        for one in &self.passes {
            out += &wgsl::declarations(&one.manifest, self.group, one.first);
            out += "\n";
            out += &one.pass().wgsl;
            out += "\n";
        }
        out
    }

    /// The call of pass `i`, made sound ([`wgsl::call`]).
    pub fn call(&self, i: usize, coord: &str, ray: &str, distance: &str) -> String {
        wgsl::call(self.passes[i].pass(), coord, ray, distance)
    }

    /// The group, the renderer's own resources `own` at the bindings it
    /// declared; `None` without a pass.
    pub fn bind_group(
        &self,
        device: &wgpu::Device,
        own: &[wgpu::BindGroupEntry<'_>],
    ) -> Option<wgpu::BindGroup> {
        let (layout, frame) = (self.layout.as_ref()?, self.frame.as_ref()?);
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: frame.as_entire_binding(),
        }];
        entries.extend(own.iter().cloned());
        for one in &self.passes {
            for (binding, bound) in (one.first..).zip(wgsl::bound(one.pass())) {
                let resource = match bound {
                    Bound::Uniform(_) => one
                        .uniform
                        .as_ref()
                        .expect("a uniform of some bytes")
                        .as_entire_binding(),
                    Bound::Texture(i) => wgpu::BindingResource::TextureView(&one.textures[i].0),
                    Bound::Sampler(i) => wgpu::BindingResource::Sampler(&one.textures[i].1),
                };
                entries.push(wgpu::BindGroupEntry { binding, resource });
            }
        }
        Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tuile passes"),
            layout,
            entries: &entries,
        }))
    }

    /// Asks every instance for this frame, once: each ready one's values
    /// are kept for the eyes that draw it; one not ready keeps what it last
    /// wrote, and is listed. A uniform written wrong is refused, naming the
    /// extension.
    pub fn frame(&mut self, frame: &PassFrame<'_>) -> Result<Vec<Waiting>, Refusal> {
        let mut waiting = Vec::new();
        for one in &mut self.passes {
            let rows: &dyn Rows = match (frame.rows, &one.rows) {
                (Some(live), _) => live,
                (None, Some(baked)) => baked,
                (None, None) => &(),
            };
            let cx = FrameContext {
                clock: frame.clock,
                params: &one.params,
                camera: frame.camera,
                eyes: frame.eyes,
                light: &frame.light,
                rows,
                quality: frame.quality,
            };
            let mut geometry = BTreeMap::new();
            let mut out = FrameOut {
                geometry: GeometryOut::new(&mut geometry),
                uniform: UniformWriter::new(&one.layout),
            };
            let readiness = one.instance.frame(&cx, &mut out);
            let values = out
                .uniform
                .finish()
                .map_err(|why| Refusal(format!("extension `{}`: {why}", one.manifest.id)))?;
            match readiness {
                Readiness::Ready => one.values = Some(values),
                Readiness::Waiting(why) => waiting.push(Waiting {
                    id: one.manifest.id.to_string(),
                    why,
                }),
            }
        }
        Ok(waiting)
    }

    /// Writes what the eye `view` reads: `tuile_frame`, and each pass's
    /// values with its places from that eye.
    pub fn write_eye(&self, queue: &wgpu::Queue, view: &View, drawn: Drawn, frame: &PassFrame<'_>) {
        let Some(buffer) = &self.frame else {
            return;
        };
        let uniform = FrameUniform::of(
            view,
            drawn,
            &frame.clock,
            (frame.light, frame.lit),
            frame.quality,
        );
        queue.write_buffer(buffer, 0, bytemuck::bytes_of(&uniform));
        for one in &self.passes {
            if let (Some(buffer), Some(values)) = (&one.uniform, &one.values) {
                queue.write_buffer(buffer, 0, &values.packed(view.eye));
            }
        }
    }
}

fn uniform_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}

/// The format a declared texture is made in.
pub fn format_of(format: TextureFormat) -> wgpu::TextureFormat {
    match format {
        TextureFormat::Rgba8Unorm => wgpu::TextureFormat::Rgba8Unorm,
        TextureFormat::R8Unorm => wgpu::TextureFormat::R8Unorm,
        TextureFormat::Rgba16Float => wgpu::TextureFormat::Rgba16Float,
    }
}

/// A declared texture with its texels, every level, and its sampler.
fn texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    id: &str,
    decl: &TextureDecl,
    texels: &[u8],
) -> (wgpu::TextureView, wgpu::Sampler) {
    use wgpu::util::DeviceExt;
    let [width, height, depth] = decl.size.extent();
    let dimension = match decl.size {
        TextureSize::D2(_) => wgpu::TextureDimension::D2,
        TextureSize::D3(_) => wgpu::TextureDimension::D3,
    };
    let label = format!("{id} {}", decl.name);
    let texture = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some(&label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: depth,
            },
            mip_level_count: decl.levels,
            sample_count: 1,
            dimension,
            format: format_of(decl.format),
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        },
        // Level after level, each whole: as `TextureDecl::bytes` counts them.
        wgpu::util::TextureDataOrder::MipMajor,
        texels,
    );
    let address = match decl.wrap {
        Wrap::Clamp => wgpu::AddressMode::ClampToEdge,
        Wrap::Repeat => wgpu::AddressMode::Repeat,
    };
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some(&label),
        address_mode_u: address,
        address_mode_v: address,
        address_mode_w: address,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    });
    (texture.create_view(&Default::default()), sampler)
}
