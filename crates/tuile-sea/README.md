# tuile-sea

A procedural sea for a rendered globe, drawn where a terrain tile's water
mask says the ground is water: wave trains band-limited by the pixel
footprint and dying with depth, shore and crest foam, the sky's reflection
and the sun's glint, over the water colour the imagery has there.

Renderer-agnostic, like `tuile-atmosphere`: the **field** a host states
([`SeaField`]), the **wave table** built from it ([`WaveTable`]), the
**uniform** a shader reads ([`SeaUniform`]) and the **shader** itself
([`WGSL`], after [`wgsl_bindings`]) are one implementation that every
renderer concatenates, so that the viewer and a film draw the same sea.

The surface is a pure function of a position and a time: no frame reads
another, and frames rendered apart meet without a seam.
