<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<!-- Copyright (c) lapoule.dev -->

# Seams without skirts

The request: *replace the terrain skirts by a gradient shader where tiles are
stitched together.* This note says how that request is read, what the skirts
still cover today that the stitching does not (measured), the laws that close
each case once the walls are gone, what a renderer is handed, what it costs,
and what stays out of scope. It was written before the code, on
`feat/seams-without-skirts` (from `main` at `184d7dc1`); section 7 records
what the code then measured.

## 1. The reading

The engine already has the stitch (`tuile_core::stitch`). From the set of
tiles a frame draws, it decides along every shared stretch of edge which tile
keeps its line (the coarser one) and which is put on it, adds to the finer
tile the vertices the coarser one has there (and the other way round), and
hands each renderer, per tile, strips of corrections that a vertex stage adds
to each vertex — the whole correction on the edge, **fading to nothing over a
band** (`BAND`, a quarter of the tile) so that the edge row does not hinge
against the row inside it. That fade is the gradient (*dégradé*): it already
exists, and it is a gradient of **position**, not of colour.

So the reading kept is the main session's: **the walls go from what is drawn,
and the seam between two drawn tiles is closed by the stitch and its
gradient**, so that neither the geometry nor the shading shows a step there.

A gradient of *colour* across the seam was considered and not taken: a colour
blend cannot close a hole (there is no fragment to blend), and the colour
steps along tile edges are the imagery's (`seams-poles-islands-colour.md`
§4), not the geometry's. It would be a separate change to the drapes.

What the reading asks that the stitch did not yet do is to be **closed by
itself, in every frame**, where today it is closed *to rounding* and the
walls take the rest. Section 2 measures that rest; section 3 is how it is
closed by construction.

## 2. What the walls still cover (measured before any change)

Measured on `main` (`184d7dc1`), on the interactive renderer under lavapipe,
by a census run on the builder (the scenes of `crates/tuile-wgpu/tests/no_seams.rs`,
each drawn with walls and without, stitched as the viewer stitches); the film
numbers are the ones `stitch::LAP` records.

| case | with walls | stitched, no walls |
|---|---|---|
| two drawn tiles a level apart, or cut from two terrain tiles | 0 px | 0 px (`stitched_tiles_show_no_seam_with_no_skirt_at_all`) |
| the same, on a real film (61 frames) | — | **25 to 37 px** touched by a hole (74 without the lap) |
| a neighbour changes level: the tile that stays slides 12 frames | 0 px every frame | **3270, 3270, 3014, 2758, 2502, 2118, 1626, 1222, 838, 454, 198** px, frames 1 to 11 |
| a tile beside an ancestor standing in for its missing neighbour (viewer), eye on the lower side | 0 px | **3276 px** |
| the same, eye on the other side | 0 px | 0 px |
| a block of same-level flat tiles, 1 km up | 0 px | 0 px |
| tiles rebased to two render origins 0.7 m apart | 0 px | 0 px here (sub-pixel at that range) — see below |

Read from the code, not measured as pixels:

- **The f32 hair.** Two tiles narrow the same line to `f32` about two origins,
  and each is placed against the render origin in `f32` again: the two edges
  are a tenth of a millimetre apart, and a rasteriser gives a sample on that
  hair to neither triangle. `LAP` pushes the moving edge a few millimetres
  past its master's to make the hair an overlap; on the film it took half the
  holes away, not all (row 2).
- **Stale placement.** The viewer rebases a tile only when the render origin
  (the camera) is more than a metre from where it last placed it
  (`PreparedTile::rebased`). Two neighbours placed at different moments are
  drawn up to a metre apart. A wall hides it; at the census's range it is
  under a pixel, close to the ground it is not.
- **More knots than the uniform holds.** A tile whose plan needs more than
  246 knots is drawn unstitched (`stitch_overflows`), over its walls.
- **Fallback ancestors are left out of the plan** (`ContentPump::restitch_now`):
  the edge of a tile beside one is open (row 4).
- **3D Tiles meshes** are never stitched (`Edges::of` is empty when a tile is
  not placed by its origin alone): they are drawn over the globe through the
  replacing stencil, which keeps the globe wherever they have nothing — no
  seam of theirs is closed by a wall today either.
- **Poles and the antimeridian**: the plan wraps east to west and a side on a
  pole meets nothing; the walls there close nothing a stitch leaves open.

## 3. The laws

**L1 — one point, one number.** Wherever two drawn tiles share a stretch of
edge, every vertex either of them has on it is drawn at one point, decided
once for that point, and the position the rasteriser receives for it is the
**same bits** from every tile that has it. Then the two triangle fans share
their edge exactly, and a rasteriser's own rule gives every sample on it to
one of them: no hair, no lap, nothing coplanar.

That is made true by construction:

1. **A lattice.** A terrain tile's origin is put on a lattice of `LATTICE`
   (4 m) when its mesh is built (`tuile_terrain::to_decoded`), and every
   frame's render origin is split into the lattice point nearest it and what
   is left (`stitch::on_lattice`). A tile's model translation is then
   *origin − lattice point*: a difference of two lattice points, exact in
   `f32` up to 67 000 km.
2. **A pin.** Each point of a shared stretch is given one position: the line
   of the **coarsest tile touching it** (a node where tiles' corners meet is
   decided as `meeting` decides it today), rounded to a grid fine enough
   (a power of two ≤ the lattice, from the tiles touching it) that the point
   less any of their origins is exact in `f32`. Each tile is handed, for
   each vertex on such a side, that point about its own origin: the same real
   number, held exactly by every tile.
3. **Drawn as pinned.** A vertex on a pinned side is drawn where its pin is:
   its mesh position is the pin, and the vertex stage adds no correction to
   it. Then `model · p` is *pin − lattice point*, rounded once, the same from
   every tile; the vertex stage adds the frame's remainder (*lattice point −
   render origin*), the same for every tile.

**L2 — the gradient.** Inside a tile the correction fades over `BAND` as it
does today: the edge is where L1 puts it, the row inside follows linearly,
past the band nothing moves. The band's target is the same canonical line as
the pins', so the gradient ends exactly where the pin is.

**L3 — a neighbour that changes level.** The pinned edge moves to its new
line **in the frame its neighbour changes**, which is the frame the
neighbour's own surface changes. The band behind it morphs from the strips
it is drawn with to the new plan's, and what drives that morph depends on
why the neighbour changed — two cases, two drivers, told apart from the
pump's own state:

- **The camera moved, and the new neighbours were on the GPU when the draw
  set asked for them.** The factor is read from the scene: the eye's
  distance `d` to the seam (the nearest pin of the sides that changed, in
  `f64`), against `d₀`, that distance when the plan changed:
  `m = ease(clamp(log₂(d₀/d), 0, 1))` for finer neighbours,
  `log₂(d/d₀)` for coarser ones (`prepare::morphed`). That is the
  screen-space error the traversal refines on (geometric error over
  distance), read at the seam; *twice* is the scene's own number, the
  geometric error halving a level, so the band has arrived when the
  traversal would refine again. No clock, no frame count: a camera that
  stops leaves the band part-way, as long as it stays; one that goes back
  runs it back through the same values.
- **A neighbour was asked for before it was on the GPU and landed late.**
  Nothing of the scene moved; the factor is the time since the plan in which
  it became the ground there, over `LANDING_MORPH_SECONDS` (0.25 s, a
  configuration value whose reason is written on it;
  `ContentPump::set_landing_morph`). This is the only clock.

How the case is told: when a draw set arrives, every tile it asks to draw
as itself that is not on the GPU is *awaited*; when an awaited tile's mesh
uploads it is *late*. A plan that draws a late tile as the ground — no
ancestor drawn standing in for it any more — drives the bands of the tiles
touching it by the clock, and the tile stops being late. Every other change
is the camera's.

**The junction.** A band whose plan changes while its factor is strictly
between 0 and 1 morphs on *from the strips it shows*: the mix
`Strips::between(was, told, m)` — the knots of both, each side's correction
mixed where each is, the corners mixed. A vertex's offset is linear in those,
so the mixed strips move every vertex exactly as the mix did; the new morph
sets off at 0 from there, under its own driver. Only the pinned edge steps,
with the neighbour's own surface (above).

The ground is closed at every factor (the edge is the pins'; the band moves
only vertices inside the tile), where the walls used to hide a hole for the
twelve frames of a slide.

**L4 — placed against this frame's origin.** A tile is placed against the
render origin of the frame it is drawn in, exactly: its model when the
lattice point changes, the remainder every frame the origin moves. No tile is
drawn where an earlier origin put it.

**L5 — every drawn tile is in the plan.** An ancestor standing in for a
missing tile is ground that is drawn, and it is planned like the others:
where it meets a tile drawn as itself, both are on one line.

**L6 — the ground is its surface.** No vertex and no triangle below an edge:
a terrain tile's drawn mesh is the mesh the source states, plus the vertices
its neighbours give it on its edges.

**L7 — continuous.** Every quantity above is a function of the drawn set,
the frame's origin and, for a tile that landed late only, the time since it
became the ground. Nothing switches on a threshold. The only step is the
pinned edge in L3, which moves in the frame its neighbour's whole surface
already steps.

## 4. What a renderer is handed

- **`Stitch`**, one a tile, as today, less the laps, plus **pins**: per side,
  where along it and the exact position about the tile's origin, for every
  vertex the side has once split. `Stitch::packed` keeps its ten header rows;
  rows 6 to 9 say which sides are pinned (where the laps were).
- **The mesh**: split where the plan gives it vertices *and* pinned
  (`stitch::drawn_mesh`), uploaded again when either changes — as a split
  mesh is today.
- **The frame's remainder**: the interactive renderer writes it in each drawn
  tile's uniform (16 bytes, every frame the camera moves); the film renderer
  in its frame uniform. The film's per-tile offset becomes *origin − lattice
  point*.
- A renderer with no vertex stage of its own (`stitch::displaced`, the seam
  instrument, the ground a camera is kept over) gets the same mesh with the
  band applied on the CPU.

## 5. What it costs

The walls cost each edge vertex once more and two triangles a segment of each
side (`Skirts::counts`). At 32 bytes a vertex and 4 an index (the interactive
renderer):

| tile | surface: vertices, indices | walls add | bytes with walls → without |
|---|---|---|---|
| a sea tile, one segment an edge | 4, 6 | +8 v, +24 i | 504 → 152 (−70 %) |
| 8 × 8 grid | 81, 384 | +36 v, +192 i | 6 048 → 4 128 (−32 %) |
| 16 × 16 grid | 289, 1 536 | +68 v, +384 i | 19 104 → 15 392 (−19 %) |
| 64 × 64 grid (a source's densest) | 4 225, 24 576 | +260 v, +1 536 i | 247 968 → 233 504 (−6 %) |

(The rows are worked out from `Skirts::counts` and checked by a test that
counts what `to_ground` builds; section 7.) What the stitch adds is
unchanged: the vertices a side gains, and a tile's mesh uploaded again when
its pins change — when what is drawn beside it changes.

## 6. Out of scope, and why

- **Stored packs and bakes that carry walls.** A pack whose meshes were baked
  with their walls keeps them; a tile whose origin is not on the lattice is
  not pinned (it is stitched as today, its walls under it). A pack by
  reference rebuilds its ground from the store and gets this change. The
  schema field `skirt_height` stays (a stored format).
- **The bake that hands its frames to a host renderer** (`tuile-bake`'s
  `Finish::Pictures`, which `tuile-hydra` draws). It has no stitch: its
  frames' tiles are shared from frame to frame and drawn as given. The
  loader hands the walls apart from the surface and that bake hangs them
  again, as before. Stitching it means stitching on the CPU per frame and
  telling the host a tile's geometry changed; that is its own change.
- **3D Tiles content** is not ground and is not stitched (§2).
- **Colour across a seam** — the imagery's step — is not geometry (§1).

## 7. Measured after

On the builder (lavapipe), `feat/seams-without-skirts`. Every row is a test;
each was seen red with the behaviour taken out (mutation control, last
column).

| case | before (§2) | after | without the behaviour |
|---|---|---|---|
| a shared vertex, two tiles, three render origins (CPU, `f32` as drawn) | to rounding | **0 m**, same bits | 6.1e-5 m apart (pins cleared) |
| a neighbour changes level, eye fixed (viewer) | 3270…198 px over 11 frames | **0 px** every frame | 3275…203 px (pins cleared) |
| a tile beside a stand-in (viewer) | 3276 px | **0 px** | 3276 px (stand-ins out of the plan) |
| the film's seam scene, both eyes (film-gpu) | 25–37 px on a real film | **0 px** | > 50 px unstitched |
| flat block, 1 km up | 0 | 0 | — |
| camera stopped part-way beside a seam | — (12-frame slide) | factor 0.5, the same pixels 5 frames later, > 1 000 px from the end picture | fails with a clock factor (0.17 at the change), and with every morph on the clock (arrived, not part-way) |
| camera on to the end, then back | — | 1 at the end; back through the same factors and pixels, bit for bit | — |
| band at 17 factors 0…1 (CPU) | — | edge on its pins, nothing past the seam, no triangle turned | fails with the mesh not pinned |
| a neighbour lands late, camera still | — | sets off, arrived after 0.25 s | stays at 0 with every morph on the camera |
| a late landing while part-way (camera still) | — | sets off at 0 from the mix shown: 0 px change in view at each step, then on by the clock | 60 694 px jump with the band restarted from its plan; stays put with every morph on the camera |

Pictures of the film's seam scene, unstitched and stitched, both eyes:
`videos/seams-without-skirts/` (in the main checkout, not committed).

Costs as §5: the walls are gone from every tile drawn, 152 bytes for a
sea tile instead of 504, 233 504 for a 64 × 64 grid instead of 247 968.

Moved, with its reason: `tuile-bake`'s identity golden (the pack's sha and
every frame's ground digest; same byte count, same selections): every
terrain origin moved to its lattice point.

