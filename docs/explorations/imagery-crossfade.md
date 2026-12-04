<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<!-- Copyright (c) lapoule.dev -->

# Imagery crossfade — the laws

Exploration note, written on 2026-11-28, before the code. Laurent's request: when
a drawn tile gets a different drape of the same imagery layer — most often a
finer one that has just arrived — the change is a smooth fade made in the
shader, not a jump. The duration is a configuration value (250 ms by default),
to be tuned by measuring.

## The one rule everything else follows

**A fade is a continuous function of a time the host gives** (amended
2026-12-03, "The two drivers" below: the rule of 2026-11-28 again, by
default). How far one picture has replaced another on a mesh is a ramp from
when the change was first drawn, over `D`: it reaches the new picture by the
clock, whatever the camera does, and the old one is let go when it has
(laws 1–12). A camera at rest always ends on the picture the budget chose,
whole.

The rule of 2026-11-30 — **a fade is a continuous function of the scene**,
laws S1–S5 — is kept behind the configuration
(`BudgetConfig::imagery_fade_driver`, `FadeDriver::Scene`). There the
weight is read from where the camera is: the texel footprint the budget
chooses the mesh's imagery level from. A camera that stops holds the blend
where it is, for as long as it stays; a camera that goes back plays it
backwards. One clock is left, isolated and named: the ramp that brings in a
picture that was waiting for its load and lands (law S3, Laurent's ruling).

Which changes of picture start a fade at all is a configuration value too
(amended 2026-12-03, laws 13 and 14, "When a fade starts" below): by
default only a sharper picture that lands late on a camera at rest, one
fade per mesh at a time. Laws 1, 5 and 11 say what a fade is once the rule
has asked for it; `FadeStart::EVERY_CHANGE` asks for one at every change,
as they were first written.

Under either, neither the core nor the shader ever reads a wall clock: the
ramp runs on the host's time (laws 9 and 12), and the budget's releases on
the budget's. There is one code path for every mode; the driver is a value
the draw set carries, not a mode of the renderer.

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

1. **When a fade starts.** Where the start rule asks for one (law 13): at
   the budget step where a drawn mesh's chosen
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
   `w = ease(clamp((t − t₀) / D, 0, 1))`, where `t` is the host's time
   this frame and `t₀` is the time the consumer first drew that drape on
   top, and `ease` is a cubic in and out: `4s³` to the half, its mirror
   after (`tuile_core::fade::weight`). `w` is computed every frame, and
   the mix happens on the GPU in the ground shader, through the same
   `blend_layer` every layer goes through.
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
5. **A third drape during a fade.** Where the start rule piles fades
   (`FadeDuring::Stack`; by default it does not, law 14): it goes on top of
   the stack as it is, with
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
    Who takes whose ground (fixed 2026-12-03): on a zoom-in the taker is a
    mesh that entered the draw set at that step, and the mesh it replaces
    is its nearest ancestor that was drawn. A mesh drawn the step before
    kept its own picture in front of any coarser mesh standing in behind
    it, so it takes nothing when that stand-in leaves; and a mesh that
    enters under an ancestor still drawn takes nothing from a coarser one
    gone above it. Where a mesh takes the ground both of finer meshes held
    in its place and of the coarser one that stood in behind them, the
    coarser picture is painted first and the finer ones over it, as they
    were on screen.
12. **One clock for every weight** (added 2026-11-30). Each drape under or
    over a top carries the budget's time at which the drape over it went on
    top (`Underlay::since`), and a drape that fades in fades from its
    neighbour's below. The consumer maps each such budget time to its own
    time on the first frame that names it, and every weight is
    `w = ease(clamp((t − t₀) / D, 0, 1))` of that `t₀`. A picture
    handed to another mesh carries its budget time with it, so it keeps its
    `t₀` and its fade goes on, rather than starting again on the new mesh.
13. **Only a change that needs a fade starts one** (added 2026-12-03,
    `BudgetConfig::imagery_fade_start`, a `FadeStart`). A fade hides a
    pop: a picture that replaces another on ground the eye is resting on.
    It costs what it hides it with: for `D` the ground is a mix of two
    pictures, less sharp than the one the budget chose. So a change of
    picture starts a fade only when all of these hold, and is made at once
    otherwise — the picture the step chose, whole, as before the
    crossfade:

    - **The camera is at rest** (`FadeStart::rest`, 100 ms by default).
      Under a moving camera every pixel moves, and the level each tile
      asks follows the camera: a hand that tilts or turns changes the
      picture of some tile at nearly every step, and a fade on each keeps
      the ground between two pictures for as long as the hand moves
      (measured below). The budget reads the camera from the need, as it
      reads everything: the view moved at a step where a tile wanted on
      screen before and after is seen from elsewhere — its distance, its
      place off the view's axis or its imagery's texel footprint changed
      (`NeedState::view_moved`). A camera at rest whose tiles arrive
      changes the need too, as the traversal refines over them, but only
      by tiles that enter, leave or change list: it is at rest. The
      relaxation's scale moves every tile's screen-space error without the
      camera, so that float is not read. The rest is counted in the
      budget's time and must outlast the time between two poses of a
      moving camera as the host sends them: the budget also steps between
      them, when a load arrives, and that step's need moves nothing.
    - **The picture was waiting for its load** (`FadeStart::landings_only`,
      on by default): the camera did not move at this step, or the change
      is a landing as law S3 classes it. A change the moving camera made
      among resident pictures is the camera's own. With the rest above this
      adds nothing; it is what a host that asks no rest keeps.
      `FadeStart::leap` (0 by default: none) is the exception such a host
      may ask: a picture that many levels sharper than the one it replaces
      fades whatever made the change. A camera that tilts or turns moves a
      tile's level one at a time, and those changes stay its own; a camera
      that arrives after a jump finds tiles preloaded several levels
      sharper than the stand-in on screen, and without the leap they pop
      beside the tiles still loading, which fade.
    - **The new picture is sharper** (`FadeStart::finer_by`, 1 level by
      default; 0 for any direction, 2 and more for a stand-in that far
      short). A coarser picture of the same layer, or the same level in
      another mosaic, shows the same ground at the screen's own
      resolution: nothing pops. A layer and its substitute are two
      pictures whatever their levels, and always pass.
    - **The mesh is not in a fade, nor just out of one** (law 14).

    A zoom's swap (law 11) is a change from the picture of the mesh
    replaced to the taker's own, and is read the same: under a moving
    camera nothing is handed over, and a coarser picture is never put over
    a tile that has a sharper one of its own. At rest, children that land
    wear their parent's picture over theirs, fading out; a parent that
    lands in place of sharper children takes nothing.

    The rule never changes which drape is worn or when: only whether the
    one before stays beside it. So a run under the default rule decides
    the drapes of a run with the fade off, and holds nothing apart for a
    fade while the camera moves.
14. **One fade per mesh at a time, and not one after another** (added
    2026-12-03). A picture that arrives on a stack already fading starts
    no fade of its own (`FadeStart::during`): by default it takes the
    place of the picture the running fade was bringing in
    (`FadeDuring::Retarget`) — the same ramp, from the same picture under
    it, with the same `t₀` (law 12), to the newest picture; the one it
    replaces is let go at that step. The picture jumps by what the two
    differ, times the weight the ramp had reached, and the fade ends when
    it would have. `FadeDuring::Cut` ends the fade there instead, the
    newest picture whole; `FadeDuring::Stack` is law 5. Where fades do not
    pile, a zoom's swap hands over the replaced mesh's top alone, not what
    was under or over it, and a taker already in a fade takes none. And
    for `FadeStart::quiet` (1 s by default, zero for none) after a mesh's
    last drape beside its top was let go for a layer, the next change of
    that mesh and layer is made at once: a tile still refining after its
    stand-in faded out sharpens as it did before the crossfade, rather
    than go soft again for each level that lands.
15. **The fades of one arrival start together** (added 2026-12-04,
    `FadeStart::gather`, zero by default: none). After a jump the sharper
    pictures of a screen land a few frames apart, and each fading from its
    own step sharpens the ground patch by patch. With a gathering time
    `G`, the first fade the rule asks for (laws 13 and 14) opens a window
    of `G`; it and every fade asked for while the window is open — a
    change of drape (law 1) or a picture handed over on a zoom (law 11) —
    carry one start, the window's end, in the budget's time. Until then
    each mesh shows the picture it had, whole: a drape fading in has
    weight 0, a picture fading out is opaque. At the window's end they
    ramp as one. A fade asked for once the window has closed opens the
    next. The picture before is held for `G` longer at most, and let go
    `D + M` after the start (law 4), not after the step that asked; a
    picture that arrives on a stack waiting to start takes the place of
    the one it was bringing in and keeps that start (law 14). The start
    is later than the step that tells it, so the draw set carries the
    budget's time of the step while a fade waits (`DrawSet::fade_now`,
    zero otherwise, so a set at rest does not change): the consumer maps
    the start to its own time as law 12 says, later by the difference.
    The rule still never changes which drape is worn or when.

## When a fade starts (2026-12-03)

`BudgetConfig::imagery_fade_start`, beside the three other values:

| | `rest` | `landings_only` | `finer_by` | `during` | `quiet` | `gather` |
|---|---|---|---|---|---|---|
| `FadeStart::DEFAULT` | 100 ms | yes | 1 | `Retarget` | 1 s | 0 |
| `FadeStart::EVERY_CHANGE` | none | no | 0 | `Stack` | 0 | 0 |

`EVERY_CHANGE` is laws 1, 5 and 11 as they were written; the tests of laws
1–12 and S1–S5 run under it. Each field is public and can be set alone.
The rule is the budget's: the draw set carries the fades it started, so no
consumer and no wire changes — but for `gather` (law 15), which adds the
step's time to the draw set and to the wire's selection. `FadeDriver::Scene` works under either; its
blends held by the camera (S1, S2) are fades of the camera's own changes,
so a host that wants them sets `EVERY_CHANGE` with it. Under the default
rule the scene's driver is left with landings at rest (S3).

**Why** (issue #449). A host filmed its screen on a replayed 15 s gesture,
a hand that tilts and turns at a constant distance, and measured the
sharpness of each still as its edge energy: 17.0 mean and 14.6 for the
worst tenth before the crossfade (11041874), 16.3 and 12.2 with it, 17.3
and 14.7 with `imagery_fade = 0`. Its draw set showed up to 127 drapes
beside a worn one for 133 drawn meshes, every item wearing the level it
asked.

**Measured in the budget's simulation** (`budget_sim`,
`fade_start::fade_start_report`: a phone as the viewer sizes it, on
cellular, seed 7; 60 steps a second). Counted from the draw set: a fade
*started* is a mesh and layer showing a drape beside its worn one with a
start not seen the step before; *from* is whether that drape is coarser,
as sharp or finer than the worn one; *coarser over* the starts that put a
coarser picture over a mesh's own; *beside* the drapes beside a worn one
in a step, the most and the mean; *inside* the share of drawn meshes, over
all steps, with one.

A hand that tilts (25° to 65°) and turns (±50°) about a point, at a constant distance, 30 s:

| rule | started | from coarser / as sharp / finer | coarser over | beside, most | beside, mean | inside | most fades on a mesh |
|---|---|---|---|---|---|---|---|
| `EVERY_CHANGE` (before) | 4188 | 479 / 2729 / 980 | 465 | 359 | 36.6 | 13.8 % | 7 |
| `imagery_fade = 0` | 0 | 0 / 0 / 0 | 0 | 0 | 0.0 | 0.0 % | 0 |
| **`DEFAULT`** | 0 | 0 / 0 / 0 | 0 | 0 | 0.0 | 0.0 % | 0 |
| rest alone | 0 | 0 / 0 / 0 | 0 | 0 | 0.0 | 0.0 % | 0 |
| landings alone | 116 | 13 / 90 / 13 | 8 | 16 | 1.0 | 0.9 % | 2 |
| `finer_by = 1` alone | 279 | 279 / 0 / 0 | 270 | 133 | 2.8 | 1.9 % | 3 |
| `finer_by = 2` alone | 31 | 31 / 0 / 0 | 28 | 15 | 0.2 | 0.2 % | 2 |
| `Retarget` and quiet alone | 1568 | 196 / 991 / 381 | 184 | 62 | 12.1 | 13.1 % | 1 |
| default, `quiet = 0` | 0 | 0 / 0 / 0 | 0 | 0 | 0.0 | 0.0 % | 0 |
| default, `finer_by = 0` | 0 | 0 / 0 / 0 | 0 | 0 | 0.0 | 0.0 % | 0 |

A pinch in and out, half to twice the distance, 30 s:

| rule | started | from coarser / as sharp / finer | coarser over | beside, most | beside, mean | inside | most fades on a mesh |
|---|---|---|---|---|---|---|---|
| `EVERY_CHANGE` (before) | 1044 | 181 / 558 / 305 | 121 | 229 | 12.2 | 6.2 % | 5 |
| `imagery_fade = 0` | 0 | 0 / 0 / 0 | 0 | 0 | 0.0 | 0.0 % | 0 |
| **`DEFAULT`** | 0 | 0 / 0 / 0 | 0 | 0 | 0.0 | 0.0 % | 0 |
| rest alone | 0 | 0 / 0 / 0 | 0 | 0 | 0.0 | 0.0 % | 0 |
| landings alone | 99 | 30 / 62 / 7 | 6 | 15 | 1.2 | 0.8 % | 2 |
| `finer_by = 1` alone | 157 | 157 / 0 / 0 | 99 | 35 | 1.7 | 1.0 % | 2 |
| `finer_by = 2` alone | 12 | 12 / 0 / 0 | 10 | 4 | 0.1 | 0.1 % | 1 |
| `Retarget` and quiet alone | 702 | 121 / 396 / 185 | 74 | 59 | 8.4 | 5.7 % | 1 |
| default, `quiet = 0` | 0 | 0 / 0 / 0 | 0 | 0 | 0.0 | 0.0 % | 0 |
| default, `finer_by = 0` | 0 | 0 / 0 / 0 | 0 | 0 | 0.0 | 0.0 % | 0 |

The 10 s after that hand stops:

| rule | started | from coarser / as sharp / finer | coarser over | beside, most | beside, mean | inside | most fades on a mesh |
|---|---|---|---|---|---|---|---|
| `EVERY_CHANGE` (before) | 20 | 6 / 13 / 1 | 4 | 18 | 0.4 | 0.3 % | 1 |
| `imagery_fade = 0` | 0 | 0 / 0 / 0 | 0 | 0 | 0.0 | 0.0 % | 0 |
| **`DEFAULT`** | 4 | 4 / 0 / 0 | 0 | 4 | 0.1 | 0.1 % | 1 |
| rest alone | 14 | 1 / 9 / 4 | 0 | 9 | 0.5 | 0.4 % | 1 |
| landings alone | 17 | 1 / 10 / 6 | 0 | 8 | 0.6 | 0.5 % | 1 |
| `finer_by = 1` alone | 10 | 10 / 0 / 0 | 6 | 6 | 0.3 | 0.3 % | 1 |
| `finer_by = 2` alone | 1 | 1 / 0 / 0 | 1 | 1 | 0.0 | 0.0 % | 1 |
| `Retarget` and quiet alone | 32 | 6 / 23 / 3 | 4 | 15 | 0.8 | 0.7 % | 1 |
| default, `quiet = 0` | 4 | 4 / 0 / 0 | 0 | 4 | 0.1 | 0.1 % | 1 |
| default, `finer_by = 0` | 14 | 1 / 9 / 4 | 0 | 9 | 0.5 | 0.4 % | 1 |

A jump to ground never seen, then 10 s still:

| rule | started | from coarser / as sharp / finer | coarser over | beside, most | beside, mean | inside | most fades on a mesh |
|---|---|---|---|---|---|---|---|
| `EVERY_CHANGE` (before) | 170 | 48 / 78 / 44 | 38 | 24 | 4.8 | 4.9 % | 2 |
| `imagery_fade = 0` | 0 | 0 / 0 / 0 | 0 | 0 | 0.0 | 0.0 % | 0 |
| **`DEFAULT`** | 15 | 15 / 0 / 0 | 9 | 5 | 0.4 | 0.5 % | 1 |
| rest alone | 173 | 49 / 80 / 44 | 41 | 25 | 4.9 | 4.9 % | 2 |
| landings alone | 173 | 49 / 80 / 44 | 41 | 25 | 4.9 | 4.9 % | 2 |
| `finer_by = 1` alone | 26 | 26 / 0 / 0 | 19 | 10 | 0.6 | 0.5 % | 3 |
| `finer_by = 2` alone | 2 | 2 / 0 / 0 | 0 | 2 | 0.1 | 0.1 % | 1 |
| `Retarget` and quiet alone | 141 | 26 / 82 / 33 | 23 | 21 | 4.8 | 5.8 % | 1 |
| default, `quiet = 0` | 15 | 15 / 0 / 0 | 9 | 5 | 0.4 | 0.5 % | 1 |
| default, `finer_by = 0` | 131 | 27 / 72 / 32 | 21 | 24 | 4.5 | 4.8 % | 1 |

The loads of the simulation are not instantaneous (120 ms and more, a
tenth of a second of jitter): pictures do land late, during the hands and
after them. What the table says:

- The fault is there before: under the tilt and turn nearly every change
  fades, most of them between two pictures as sharp as each other (the
  same level in another mosaic, or handed from mesh to mesh) or from a
  finer one, and a mesh carries up to seven fades at once.
- Under the default rule a moving hand starts none and holds no drape
  apart: every step draws the items of a run with the fade off (held by
  the test below over ten seconds of the hand).
- The rest alone is what keeps the hand free of fades. The other
  conditions alone do not: landings only, or sharper only, still fade
  under it, and one fade at a time alone leaves as many meshes inside
  one.
- At rest the default keeps the fades from a coarser picture — the pops —
  and drops those between pictures as sharp as each other or from a finer
  one, which the rest alone keeps (14 against 4 after the stop, 173
  against 15 after the jump). It counts fewer than `finer_by = 1` alone
  after the jump (15 against 26): there the swaps of the jump's own step
  fade too, and a stack handed over counts once for each fade in it.
- The quiet changed nothing on these hands: no mesh had a second landing
  within a second of its fade. It is there for the tile that refines
  level by level at rest.

`fade_start::a_moving_hand_starts_no_fade_and_a_landing_at_rest_still_fades`
holds the default to it.

**Not measured here**: the picture. The simulation counts fades; whether
the ground is as sharp as with the fade off under the hand, and whether a
landing at rest is as smooth as before, is the host's film to say. And two
numbers are first proposals: the rest (a host whose moving camera sends
fewer than ten poses a second needs a longer one) and the quiet.

## The two drivers (2026-12-03)

What a fade's weight follows is a configuration value,
`BudgetConfig::imagery_fade_driver`, beside `imagery_fade` and
`imagery_fade_lag`:

- `FadeDriver::Time`, **the default**, interactive and batch alike. Laws
  1–12 as they are written above. Every fade — a drape changing level on a
  mesh, a layer and its substitute, a zoom's swap of meshes (law 11), a
  picture landing — is the ramp `w = ease(clamp((t − t₀) / D, 0, 1))`
  from the consumer's first frame of it (laws 2 and 12). The drape under
  it, or the picture over it, is released `D + M` of the budget's time
  after the change (law 4), wherever the camera is. Every stack is a ramp
  still running: kept from eviction and from the room the budget's own work
  makes (law 7), and counted as work left (`BudgetStats::fades_ramping`).
  The step still tells each fade's class and footprint (`Underlay::landed`,
  `Underlay::ratio`); under this driver nothing reads them.
- `FadeDriver::Scene`. Laws S1–S5 below, unchanged: the decisions are those
  of before the flag, digest for digest (checked on five profiles, six
  motions and two seeds of the budget's simulation, 60 runs).

A host sets it on its configuration before it builds the budget
(`cfg.imagery_fade_driver = FadeDriver::Scene`); one that sets nothing gets
the clock. The budget reads it where a stack's drapes are let go and kept
(`fade.rs`: `Stack::covers`, `Stack::ramping`); the draw set carries it to
the consumer (`DrawSet::fade_driver`, on `tuile-web`'s wire with `D`),
which weighs each fade through `tuile_core::fade::driven`. Deterministic
under either (S4): the release is a function of the step's time and, for
the scene, its footprints.

**Why the clock is the default** (decided with Laurent, 2026-12-03: a
flag, the clock by default). Measured on a phone (iPhone 12 Pro Max) replaying a
user's 109 s camera path, sea off, three runs each, the picture's sharpness
as its mean edge energy:

| | sharpness |
|---|---|
| before the zoom's swap and the scene's weight (42ea14e0) | 31.0 / 30.3 / 31.0 |
| the zoom's swap faded, weights by the clock (507743c0) | 30.7 / 30.0 |
| the scene's weight (a3e71e96) | 22.5 / 17.3 / 19.8 |

The frame rate is the same. With the scene's weight the two finest imagery
levels are worn about half as often. That is the law doing what it says: a
camera inside a band is shown the finer picture at a part of its weight
(S1), for as long as it stays there (S2). Neighbouring tiles sit at
different footprints, so at different weights: the picture is uneven at
rest. And the held blends are bytes: in the simulation's zoom, at rest,
306 stacks and 92.6 MB on the desktop and 104 stacks and 30.8 MB on the
handheld, against none
by the clock (`fade::by_the_clock_a_camera_at_rest_after_a_zoom_holds_no_fade`
and its counterpart by the camera).

What the clock gives up is the request S1–S5 answered: a camera stopped
mid-course sees the fade run to its end, and one that goes back sees a new
fade forward (law 6).

## The scene's weight (2026-11-30, second request)

Under `FadeDriver::Scene` only (see "The two drivers").

Laurent, 2026-11-30: « au niveau des shaders de texture : à mi-course, on
devrait voir l'état transitoire si la caméra s'arrête ». And, about the
preloading the same day: driven by laws of the scene, not by timers. Laws
1–12 give every weight as an eased ramp of time since the change: a camera
that stops in the middle of a zoom sees the fade run to its end anyway, and
one that goes back sees a new fade forward. Laws S1–S5 replace that
weight. Laws 1, 3, 5, 7, 8 and 11 keep their events (when a stack starts,
grows, hands its picture over, gives way); what changes is how far each
fade has come and when its drapes are let go (law 4 becomes S2).

### What was evaluated first: a continuous imagery level

The direction proposed with the request was a trilinear filter across tile
levels: the camera's continuous level `λ`, the two levels around it both
resident, and the fractional part of `λ` as the weight. Written out, it
does not fit the level choice as it is. The budget asks one imagery level
per mesh and layer, with a ±½-level hysteresis (`imagery::needed_level`:
level `k` is kept while `k − 1.5 < λ ≤ k + 0.5`, `λ = log2(ratio)`). For
the weight to be a function of `λ` alone, with every discrete switch where
it is already 0 or 1, the up-switch to `k` must fall where the weight of
`k` is 0 and the down-switch from `k` where it is 1. The up-switch lies
above the down-switch, so that is impossible with one level asked: it needs
**both levels asked across the band** — a second drape need per mesh and
layer, about a quarter more bytes when the second is the coarser and four
times more when it is the finer, held always (the bands tile the line). It
is a change of the need, the walk and the marks in `downstream.rs` and
`engine.rs`, which PR #380 is rewriting. It is not taken here; it remains
open, and S1 is written so that it can become it (S5).

### Laws

S1. **What the weight is read from.** Each stack belongs to one mesh. Its
    weight is read from that mesh's texel footprint this step —
    `TexelFootprint::ratio` of the tile's imagery need, under the LOD's
    relaxation (`TexelFootprint::relaxed`), exactly the number
    `needed_level` chooses the mesh's level from — as the continuous level
    `λ = log2(ratio)`. A drape of level `n` put over a drape of level `o`
    comes in with the scene's weight

    - `s = clamp((λ − (n − ½)) / H, 0, 1)` when `n > o` (a finer picture:
      the camera closing in),
    - `s = clamp(((n − ½) − λ) / H, 0, 1)` when `n < o` (a coarser one:
      the camera moving away),
    - `s = 1` when `n = o` (the same level: another source, or the same
      texels in another mosaic — no scene variable tells them apart; S3),

    where `H` is the width of the level's hysteresis, one level
    (`imagery::HYSTERESIS_LEVELS`). `n − ½` is where the camera's motion
    makes the budget ask level `n`, from either side: the up-switch from
    `n − 1` and the down-switch from `n + 1` both fall at `λ = n − ½`.
    So the weight is 0 at the step that asks the new picture, and it is 1
    exactly where the next switch in the same direction falls (`n + ½` going
    in, `n − 1½` going out): a steady zoom never has two of its own fades
    running at once. Every term is a function of the camera's position and
    the levels: no time, no step count. It is continuous in `λ`, so in the
    camera; it has no step at a level switch in either direction, because
    the switch to `n` happens where its weight is 0 and the next one where
    it is 1. A picture handed over on a zoom (law 11) fades out with
    `1 − s`, `s` taken between the taker's top (`n`) and the picture (`o`),
    on the taker's footprint. A mesh drawn in the place of others (a
    stand-in) reads the finest footprint of the tiles it serves; one whose
    footprint the step does not know at all has no scene weight, `s = 1`.
    For a picture that landed late, `n − ½` is replaced by the old
    picture's edge (S3's junction).

S2. **Residency.** Both pictures stay on the stack, resident and protected
    from eviction (`Protection::Fading`), for as long as the weight that
    covers the lower one is below 1 — including 0, where the lower one is
    the whole picture — possibly forever: a camera parked half a level into
    a band holds both. The budget releases the lower drape at the first
    step where the weight over it is 1 (S1 at the step's footprint, and S3's
    ramp over). It tests `s = 1` with the same arithmetic as `needed_level`
    (comparisons of the ratio against exact powers of two and `√2`), so the
    release is the same on every platform. Nothing is reserved: the held
    drapes are resident drapes of the drape class, in the shared pool,
    counted at their acknowledged bytes and apart in the statistics
    (`BudgetStats::fading`, `fading_bytes`), as in law 10. No setting per
    device. The present need comes first. Under the platform's pressure, or
    the drape class over its effective target and overflow, every stack
    collapses to its top (law 8), whatever its weight. And a blend the
    scene alone holds — which may stay for as long as the camera does — is
    kept from the eviction's sweep but not from the room the budget's own
    work makes (`make_room`): a load the view needs, or a preload, that
    finds no room may take its drape, and that blend ends there, on the
    picture the step chose (`Budget::kept_from_work`). A landing's ramp
    keeps its drapes as law 7 says. Measured: with every blend kept from
    that room too, a headset at rest held 16 MB of blends with its drapes
    at 93 % of their target, and ground a quick turn uncovered was covered
    nine levels short (`newly_visible_ground_is_covered_the_step_it_appears`);
    collapsing them all above the sweep's low watermark instead fixed that
    but turned 1 884 of the desktop zoom-in's fades into jumps. A
    simulation that waits for the budget to have nothing left to do counts a
    landing's ramp still running as work left (`BudgetStats::fades_ramping`),
    and a blend the scene holds as not: it stays for as long as the camera
    does. What it costs on the
    simulation's zoom is under "What was measured".

    Once the weight over a drape has reached 1 and the drape has been let
    go, a camera that turns back does not get it back from the stack: the
    level's own hysteresis rules until the next switch, which fades in from
    there. Moving back plays the blend backwards for as long as both
    pictures are held, i.e. inside the band.

S3. **Two cases, two drivers** (ruled by Laurent, 2026-11-30: « s'il
    s'agit d'un remplacement de tuile qui était en attente de chargement :
    temps écoulé… alors que s'il s'agit d'un remplacement de tuile dû au
    mouvement de la caméra et que les tuiles sont dans le GPU : emplacement
    de la caméra »).

    1. *The camera's motion, both pictures on the GPU.* The weight is the
       scene's alone (S1): a camera stopped mid-course holds the
       intermediate state; going back plays it in reverse. No clock.
    2. *A picture that was waiting for its load and lands.* The weight
       follows the time since it landed — the ramp
       `r = ease(clamp((t − t₀) / D, 0, 1))`, `t₀` the consumer's
       first frame of it on top (laws 2 and 12) — capped by the scene:
       `min(s, r)`. This is the only clock in the crossfade.

    **How a fade is classed, from the budget's state alone.** At the step
    where a mesh's worn drape changes, the change is a landing (case 2)
    when the new drape came onto the GPU in this very step (an
    `Event::Drawable` among the step's arrivals), or when the level the
    footprint asks did not move at this step and only what is worn did
    (`DrapeChoice::need` the same before and after: the worn drape caught
    up with a need that was already there, so the picture was waiting).
    Otherwise it is the camera's (case 1): the need moved this step and
    the drape for it was already resident. A zoom's swap (law 11) is a
    landing when the taking mesh, or a drape it wears, came onto the GPU
    this step (a zoom-in's children, waited for), and the camera's when
    every piece was resident (a zoom-out onto a parent the fallback chain
    kept). A layer switched for its substitute follows the same rule.
    The class travels with the entry (`Underlay::landed`) and is part of
    the digest.

    **The junction** (a landing while `0 < s < 1`). `min(s, r)` starts at
    0 — the old picture, no jump on landing — rises with the ramp, meets
    the scene's weight wherever it is by then, and from there is the
    scene's: never above it, never a jump, and a camera that moves during
    the ramp moves the cap with it. One refinement: for a landing, the
    band is counted from the **old** picture's level (`scene_anchor`:
    `o + 1` going in, `o − 1` going out) rather than the new one's. The
    two are the same for neighbouring levels. They differ when what is
    replaced is a stand-in several levels coarser (the globe loading at
    rest, a teleport): no band of the camera's joins that stand-in to the
    new picture, the camera is far past where it would have stopped being
    asked, so its scene weight is 1 and the ramp alone brings the new
    picture in. Counted from the new level, the scene's weight would be
    anywhere from 0 to ½ at rest, and a globe loaded at rest would stay
    half on its stand-ins for good.

    The options weighed for a landing, and why the others are out: its
    scene weight at once (no clock, but a jump of `s`, the whole picture
    after a fast zoom); a band anchored where it landed (no clock, no
    jump, but a camera at rest never moves it: the ground would never
    sharpen at rest); holding the old picture until the scene comes back
    to 0 (the same fault).

    **The one number left** is the ramp's duration `D`,
    `BudgetConfig::imagery_fade`, 250 ms by default: long enough that a
    picture landing is not a flash at 60 Hz (fifteen frames), short
    enough that a landing is visibly done within a glance; a configuration
    value, the same in every mode, carried to the consumer with the draw
    set (`DrawSet::fade`), never a constant in the shader or the pump. The
    budget covers it as before: a drape under a landing is released only
    once `D + M` of the budget's time have passed since the landing
    (`M` = `imagery_fade_lag`, the consumer's lag), as well as `s = 1`
    (S2). A camera's change is released on `s = 1` alone.

S4. **Determinism.** What enters `decide` is the step's input: the view
    (from which the footprints come), the arrivals, the budget's time.
    Every release is a function of those: the footprint ratio (`f64`,
    computed with correctly rounded operations), the levels, and the
    budget's time for S3's cover. Nothing the executor measures — not the
    host's time, not a weight it computed, not a frame count — enters it.
    The draw set carries each stack's footprint ratio (`Underlay::ratio`)
    with the levels, so the consumer computes `s` from the step's own
    numbers; the digest hashes them. `log2`, which is not correctly rounded
    everywhere, is only ever taken by the consumer, for the weight drawn.

S5. **What is left open.** The pair need of the evaluated direction above
    (both levels asked across the band, so that a zoom-in's finer picture
    is resident before its weight leaves 0 and S3's ramp is almost never
    used) is the next step, after #380. S1's law stays as it is: only the
    request moves earlier.

## What was measured (2026-11-30)

The zoom of the budget's simulation (`budget_sim`, `fade::a_zoom_fades_the_imagery_both_ways`:
the approach, the climb to 200 km, the hold, the descent), counted per phase
from the budget's own statistics (`BudgetStats::drapes_changed`,
`layers_switched`, `meshes_swapped`, `fades_started`, `fades_refused`,
`fades_yielded`, `fades_inherited`). See the PR for the numbers. The
statistics stay: a board reads them like the others.


### The scene's weight on the same zoom (second request)

`fade::a_zoom_fades_the_imagery_both_ways`, seed 4, with the new column
`landed` (`BudgetStats::fades_landed`), `fading` the most stacks held in a
step, `bytes` the most bytes held apart for fades in a step
(`fading_bytes`), and what is held at the phase's last step.

Desktop, before (time-keyed weight, laws 1–12):

| phase | started | fading | bytes most | held at end |
|---|---|---|---|---|
| approach | 239 | 104 | 53.5 MB | 56 stacks, 32.9 MB |
| zoom out | 502 | 145 | 76.5 MB | 138, 47.5 MB |
| hold | 184 | 279 | 49.6 MB | 202, 17.1 MB |
| zoom in | 385 | 292 | 71.7 MB | 39, 15.0 MB |
| rest | 40 | 41 | 56.6 MB | 0, 0 |

Desktop, after (laws S1–S5):

| phase | started | of which landed | fading | bytes most | held at end |
|---|---|---|---|---|---|
| approach | 251 | 218 | 176 | 36.7 MB | 151 stacks, 34.3 MB |
| zoom out | 483 | 132 | 354 | 152.7 MB | 354, 101.4 MB |
| hold | 27 | 3 | 680 | 103.8 MB | 659, 59.8 MB |
| zoom in | 385 | 26 | 690 | 147.5 MB | 359, 147.5 MB |
| rest | 20 | 20 | 373 | 164.6 MB | 373, 164.6 MB |

Handheld, after: the most held in a step 18.2, 31.8, 19.2, 36.7 and
13.6 MB by phase (before: 12.6, 17.1, 5.9, 16.1, 2.8 MB); 77 stacks and
12.6 MB still held at rest. No step had the drape class over its target in
either profile, before or after, so no stack gave way to pressure.

What it says: the residency of S2 costs what it says it costs. A camera
that stops inside a band keeps both pictures, so at rest the desktop holds
373 stacks and 165 MB apart for blends the scene holds half way, where the
time-keyed fade had let all of them go; the most held during a zoom
doubles (76.5 → 152.7 MB). It is counted in the drape class, in the shared
pool, with no reservation: under pressure it all goes at once (law 8), and
the budget's own loads and preloads may take a blend's drape when they find
no room (S2) — how often that happened on this run is not counted. And
most of the zoom's fades are the camera's (zoom out 351 of 483, zoom in 359
of 385): at the step the need moved, the picture it moved to was
already resident — on the way in too, which this run does not explain by
itself (preloading is the likely reason; not measured) — so the scene
drives them, not the clock.

## What the code is

- `tuile_core::fade::driven` (what a fade is weighed with under the
  configured driver), `scene` (the scene's weight, S1), `weight` /
  `weight_at` (the ramp: every fade's by the clock, a landing's by the
  camera, S3) and `drawn` (the two together): the law of `w`,
  evaluated by the consumer for the drapes fading. `blend_layer` in
  `raster.wgsl` takes it as the layer's opacity and multiplies the layer's
  mask by it, on the GPU. At opacity 1 the arithmetic is the same as before,
  operation for operation.
- `tuile-budget`: `fade.rs` keeps the stacks, starts and ends fades, and
  protects their drapes. Whether a change starts one is
  `FadeStart::admits` (`config.rs`), asked in `Fades::step` for a drape
  replaced and in `Fades::hand_over` for a swap; the camera's rest comes
  from `NeedState::view_moved` through the step's `Clock`. The step counts
  what the rule spared and what joined a running fade
  (`BudgetStats::fades_spared`, `fades_joined`). It runs between the draw set and the marks of each
  step. The draw set carries `DrawSet::under`, `DrawSet::fade` (`D`) and
  `DrawSet::fade_driver`.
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
- `tuile-web`'s wire carries `under` (with `since`, `over`, `landed` and
  `ratio`), `D` and the driver to the page.

## Not in this note

The film renderer of the pack (`tuile-film-gpu`) draws drapes baked per frame
and has no stack yet. Giving it the same fade means recording underlays in the
pack and binding them in its resolve pass, with `tuile_core::fade::weight` as
its law and the film's time as its input. It is the next step, and it is
described here so the law stays one law.
