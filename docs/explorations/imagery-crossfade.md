<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<!-- Copyright (c) lapoule.dev -->

# Imagery crossfade — the laws

Exploration note, written on 2026-11-28, before the code. Laurent's request: when
a drawn tile gets a different drape of the same imagery layer — most often a
finer one that has just arrived — the change is a smooth fade made in the
shader, not a jump. The duration is a configuration value (250 ms by default),
to be tuned by measuring.

## The one rule everything else follows

**A fade is a continuous function of a time the host gives.** The interactive
viewer gives its frame time. A film, a headless run or a bake give their own
time (frame index / fps), so the same frames give the same pictures, byte for
byte, every run. Neither the core nor the shader ever reads a wall clock. A
host that does not move its time freezes every fade where it is. There is one
code path for every mode, with no switch. The duration sets the fade and
never turns it on or off.

## Vocabulary

- **Stack**: what one drawn mesh wears for one layer. A **bottom** drape is
  drawn opaque. Above it are up to two drapes **fading in**, each with the
  time it went on top. The top of the stack is the drape the budget chose.
  Without a fade, the stack is the one drape the mesh has always worn.
- **Underlay**: a drape of a stack that is not its top (`DrawSet::under`, one list beside the items, sorted by
  mesh: a draw set with no fade in it carries an empty list and nothing
  per item).
- `D`: the fade duration (`BudgetConfig::imagery_fade`, 250 ms).
- `M`: the consumer's lag the budget covers
  (`BudgetConfig::imagery_fade_lag`, 100 ms).

## Laws

1. **When a fade starts.** At the budget step where a drawn mesh's chosen
   drape for a layer changes (finer, coarser, the tile's own replacing an
   ancestor's, or the other way round), and the drape it wore is still
   drawable, the old drape becomes the bottom of a stack and the new one goes
   on top. A layer and its substitute are one picture of the ground: a mesh
   that goes from the layer to its substitute, or back, fades like any other
   change of drape (amended 2026-11-30). A change to another imagery source
   that is not the layer's substitute is not a fade. A mesh that starts being
   drawn where nothing was drawn has nothing to fade from; one that takes the
   ground of meshes that leave the draw set is law 11.
2. **What is bound during a fade.** The mesh is dressed with every drape of
   the stack, bottom first, then the pictures fading out over it (law 11),
   on the **same surface** in one draw (or in the draw's later passes when
   the slots run out). There are never two
   surfaces, so there is no z-fighting. The bottom is drawn opaque. Each
   drape above is mixed over what is under it with the weight
   `w = smoothstep(clamp((t − t₀) / D, 0, 1))`, where `t` is the host's time
   this frame and `t₀` is the time the consumer first drew that drape on
   top. `w` is computed every frame, and the mix happens on the GPU in the
   ground shader, through the same `blend_layer` every layer goes through.
   At `w = 1` the picture is exactly the new drape's.
3. **The swap order: never a gap.** The new drape is uploaded and
   acknowledged before the budget chooses it, so it is drawable by
   construction. It is bound with the old one still under it. Only after the
   fade has ended does the old one leave the stack. A frame can show both.
   No frame ever shows neither.
4. **When the old drape is released.** The budget drops an underlay at the
   first step where a drape above it has been on top for `D + M` of the
   budget's time. `M` covers the steps between the budget's decision and the
   consumer's first draw of it. With a consumer that lags by `M` or less, the
   weight is exactly 1 when the underlay goes, and nothing moves on screen.
   Once out of the stack, the old drape is an ordinary resident drape that is
   no longer drawn. The eviction pass frees it, or keeps it cached, as it
   would any other.
5. **A third drape during a fade.** It goes on top of the stack as it is, with
   its own `t₀`. The picture at that instant is what it was, so the change is
   continuous. From then on it is `mix(mix(A, B, w_B), C, w_C)`, which moves
   only towards C: there is never a return to an older picture. A stack holds
   at most a bottom and two fading drapes. A fourth drape inside one hold
   (three changes of drape on one mesh in under `D + M`) drops the bottom, and
   the oldest fading drape becomes the bottom, drawn opaque. That is the one
   jump the law allows. It is bounded by what that drape had left to fade,
   and it is the oldest fade, so the one furthest along. The top is always
   the drape the budget chose. A fade never delays a drape, so a bake or a
   film decides the same drapes it decided before.
6. **Coming back to an older drape** (for example a zoom-out that chooses the
   coarse drape again) is a new top like any other. The picture fades
   forward to it. It does not snap back.
7. **A drape removed or evicted.** A drape on a stack is protected from the
   budget's own eviction for as long as it is on the stack
   (`Protection::Fading`). If a host's memory release takes it anyway
   (`release_beyond`, `release_source`), the next step drops it from the
   stack. On the consumer, the lowest drape of a stack that it still holds is
   always drawn opaque. The surface may jump to the newer picture, but it is
   never left bare: no hole, no base colour, no black. A mesh that stops being
   drawn takes its stacks with it.
8. **Under memory pressure the fade gives way.** When the platform signals
   pressure (`Pressure` other than `Normal`), or when the drape class is over
   its effective target (its share of the pool as the view sets it), every
   stack collapses to its top and no new fade starts. The picture jumps to the
   drape the budget chose. That drape is drawable, so there is no hole. The
   underlays lose their protection in the same step, before the eviction pass
   runs. A drawn tile, its fallback chain and the floor are never touched by
   any of this: the fade only adds protection, for a bounded time, and only
   while there is room.
9. **The host does not move its time** (pause, a film frame being
   converged). Every `w` stays where it is, and the picture does not change.
   The budget's release runs on the budget's clock. In a film both clocks are
   the film's, so both stop together. A host that never gives a time draws
   `w = 0`, which is the old picture, until the budget drops the underlay.
   That is the old jump, one hold later.
10. **The budget sees two resident drapes.** Both are in the ledger at their
    acknowledged bytes, in the drape class, inside the shared pool. No
    reservation is set aside. The underlay is counted where it always was, a
    resident drape, and for `D + M` its eviction waits. The step's statistics
    count it apart (`BudgetStats::fading`, `fading_bytes`), so a board can show
    the transient. It is released by law 4, or law 8 under pressure.
11. **A zoom hands the picture over** (added 2026-11-30). On a zoom the
    terrain mesh itself is replaced: a parent by its children on a zoom-in,
    children by their parent on a zoom-out. The meshes that leave the draw
    set and the ones that take their ground are different meshes, so laws
    1–10, which follow one mesh, never see it. The new drape appeared at
    once, and that was the jump left on every zoom. Now, at the step where
    drawn meshes leave the draw set and an ancestor or a descendant of
    theirs that is drawn takes their ground, the taker wears its own drape
    and, **over** it, the picture each mesh it replaced wore. Each is
    mapped onto the taker's uv square (the zoom-in's parent drape through
    the child's quarter of it, the zoom-out's child drapes each on its
    quarter of the parent) and **fades out**, at opacity `1 − w`. It fades
    out rather than in because what was replaced may not cover the whole
    taker (a zoom-out where only some children were drawn): the taker's own
    drape is drawn opaque under everything and covers all of it, so where
    no old picture reaches, the new one shows, as before. Everything is on
    the taker's surface, in one draw: never two surfaces. The picture handed
    over is the replaced mesh's whole stack: its top first, then the drapes
    under it, top-most first, each fading out from when the drape over it
    went on top, then the pictures it was itself fading out. So the first
    frame after the swap is the old picture, and a picture handed over
    twice (a parent to its children, then the children to theirs, inside
    one hold) keeps fading from where it was. The one approximation: a mesh
    replaced while two drapes were fading in on it hands over a picture that
    differs from its own by part of the older fade. At most eight
    (`MAX_OVER`) pictures fade out over a mesh's drape for a layer; one more
    drops the oldest, the most faded out, a jump bounded by what it had
    left. Each picture leaves the stack `D + M` after its swap (law 4), is
    protected from eviction while on it (law 7), and gives way under
    pressure with the rest (law 8). Laws 2, 3, 6 and 9 apply unchanged.
12. **One clock for every weight** (added 2026-11-30). Each drape under or
    over a top carries the budget's time at which the drape over it went on
    top (`Underlay::since`), and a drape that fades in fades from its
    neighbour's below. The consumer maps each such budget time to its own
    time on the first frame that names it, and every weight is
    `w = smoothstep(clamp((t − t₀) / D, 0, 1))` of that `t₀`. A picture
    handed to another mesh carries its budget time with it, so it keeps its
    `t₀` and its fade goes on, rather than starting again on the new mesh.

## What was measured (2026-11-30)

The zoom of the budget's simulation (`budget_sim`, `fade::a_zoom_fades_the_imagery_both_ways`:
the approach, the climb to 200 km, the hold, the descent), counted per phase
from the budget's own statistics (`BudgetStats::drapes_changed`,
`layers_switched`, `meshes_swapped`, `fades_started`, `fades_refused`,
`fades_yielded`, `fades_inherited`). See the PR for the numbers. The
statistics stay: a board reads them like the others.

## What the code is

- `tuile_core::fade::weight`: the law of `w`, one function, evaluated every
  frame for the drapes fading in (a few tiles at a time). `blend_layer` in
  `raster.wgsl` takes it as the layer's opacity and multiplies the layer's
  mask by it, on the GPU. At opacity 1 the arithmetic is the same as before,
  operation for operation.
- `tuile-budget`: `fade.rs` keeps the stacks, starts and ends fades, and
  protects their drapes. It runs between the draw set and the marks of each
  step. The draw set carries `DrawSet::under` and `DrawSet::fade` (`D`).
  Digests feed `under` only when it is not empty, so a run without any
  transition keeps its digests unchanged. The draw set's update notes, per
  step, the drapes replaced on a drawn mesh, the meshes that left the draw
  set and the meshes whose item changed; `fade.rs` pairs a mesh that left
  with the drawn ancestor or descendant that took its ground, walking the
  parent links the need told, and maps its picture onto the taker with the
  footprints the need told (law 11).
- `tuile-wgpu`: the pump takes the host's time (`ContentPump::set_time`),
  stamps `t₀` the first frame it draws a budget time (`Underlay::since`,
  law 12), dresses the stack — the drapes under, the worn one, the pictures
  over — and each frame writes the weights of the tiles that are fading
  into their imagery tables, one minus the weight for a picture fading out.
  While a fade runs, `revision` moves with the time, so a host that draws
  only on change keeps drawing until the fade is over. Every host that
  draws through the pump — the native viewer, the web page (WebGPU and
  WebGL2 alike), Bevy, a film made on the interactive path — gets it.
- `tuile-web`'s wire carries `under` (with `since` and `over`) and `D` to
  the page.

## Not in this note

The film renderer of the pack (`tuile-film-gpu`) draws drapes baked per frame
and has no stack yet. Giving it the same fade means recording underlays in the
pack and binding them in its resolve pass, with `tuile_core::fade::weight` as
its law and the film's time as its input. It is the next step, and it is
described here so the law stays one law.
