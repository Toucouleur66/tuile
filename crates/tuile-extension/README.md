<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<!-- Copyright (c) lapoule.dev -->

# tuile-extension

What a host links to add something of its own to a scene, in every renderer:
geometry in the world, and one pass over the picture. The design is
`docs/explorations/extensions.md`.

An extension is data and functions. Its **manifest** says what it is: an
identifier and a version, its parameters, the WGSL function it contributes,
the uniform and the textures that function reads. An **instance** is asked
once a frame for its values. The engine owns the rest: every GPU object, the
bindings, the order, the composition, the budget. There is no device here and
no wall clock.

- `Manifest`, its JSON form and its digest, which a film records;
- `ParamDecl` and `Params`: parameters in the scene language's own types,
  with a range and a default, refused by name;
- `UniformField` and `UniformValues`: a uniform declared field by field, laid
  out here, whose positions are f64 on the Earth until the eye that draws
  them is known;
- `TextureDecl`: textures the renderer makes, and what they weigh;
- `FrameContext`, `Readiness`, `FilmRecord`: a frame's inputs, whether the
  instance is ready for it, and what a film keeps of who drew it;
- `Rows` and `BakedRows`: a host's data, live or baked with a film;
- `Offered`: what a host was built with. A scene's use of it is asked by
  identifier, version and parameters (`Offered::used`), and refused with what
  the host has;
- `Registry`: the uses, checked, each asked once what it reads of the scene
  over the film (`Extension::needs`: relief at a level, the rows of named
  sources). Its `record`, known before a GPU is set up, says apart what the
  extensions change of the film's pack and what is only drawn;
- `wgsl`: the declarations a pass is assembled with, the same in every
  renderer;
- `check` (feature `check`): the shader profile, for a host's own tests. The
  renderers hold every pass to it when they are given one.
- `gpu` (feature `wgpu`): the renderers' side, never a host's — what the
  viewer (`tuile_wgpu::PicturePasses`) and the film
  (`tuile_film_gpu::FilmGpu::set_picture_passes`) both build of a registry's
  passes: their group, their WGSL, their values each frame.

## The pass

```wgsl
fn mist_over(coord: vec2u, ray: vec3f, distance: f32) -> vec4f
```

The output pixel, the unit direction of its line of sight, the metres to what
the frame drew there (`TUILE_FAR` for nothing); back, premultiplied and in the
scene's own linear light, the light added and the share hidden. Functions,
constants and structs only, each named with the manifest's prefix.

## Where it sits

It depends on `tuile-overlay`, for the shapes a host states. The scene
language, the renderers and the viewer depend on it; the engine's core and its
budget do not know it exists.
