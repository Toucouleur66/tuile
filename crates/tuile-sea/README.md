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

What a tile's sea texture holds — the water colour the imagery has there
and a depth, land where there is none — is **derived** on the GPU from the
tile's water mask and the imagery it wears ([`derive_wgsl`], two compute
passes, [`SeaDeriveParams`]): the mask decides, except within a band about
its shoreline, where the imagery's colour does, so the waterline is the
imagery's own; the depth follows the colour and leaves the beach gently
with the distance to the shore. A device without compute binds the mask
alone.

The texture belongs to the **drape** — the imagery worn — not to the tile
wearing it: a source's picture changes between its levels (a coarser
mosaic, darker, reads deeper), so a tile standing in for finer ones in an
ancestor's drape wears that drape's sea through the same uv transform, and
the sea is cut only where the picture is.

The shore is looked for past the tile's edges too: the four neighbours
lend their masks ([`SeaNeighbour`], the neighbour's own or its parent's
quadrant standing in for it), so the sea bed leaves a beach just over the
edge as gently as any other, and no seam in the depth follows a tile edge.
A drape derived without a neighbour is derived again when it arrives.
