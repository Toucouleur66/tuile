<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<!-- Copyright (c) lapoule.dev -->

# Learned water parameters — a specification before code

Exploration note, written on 2026-12-20. **Nothing is implemented.** This note
states the contract a learned model must meet to replace the hand rules that
parameterise the procedural sea (`tuile-sea`, pull requests #418 and #419),
the rule for contiguous tiles, the fallback, and how each claim will be
verified. Code follows only once this note is agreed.

## 1. The problem

The sea derives its parameters from the imagery under it with rules tuned by
hand:

- **depth** is read off the green channel (`sea_depth_of_colour`, derive.wgsl:
  150 m in black water down to 0.3 m over bright sand, and a "surf" rule);
- the body hands over to deep water by `smoothstep(25, 110)` of that depth;
- the opacity is `1 − exp(−0.45 · d)`, one attenuation for every water on the
  planet;
- the deep colour is one constant (`SeaField::DEEP`);
- about forty more constants sit in `sea_compose` (sea.wgsl).

What this costs, measured in December:

- an acquisition seam of the imagery becomes a hard edge of depth;
- a tile derived over a picture not yet there reads as open water with no
  colour;
- a lagoon reads at 0.3 m;
- nothing tells a lake, a turbid river, a polar sea or a lagoon apart.

### Measured: the water mask only knows the sea

The terrain's `watermask` extension was read over the reference sites, and
again at Lake Geneva, Lake Tahoe and Lake Baikal from level 6 to level 12, on
2026-12-20. JRC Global Surface Water occurrence (≥ 50 %) was read over the
same footprints for comparison.

- **Lakes, rivers and fjords read as land at every level.**

  | Footprint | Terrain mask | JRC |
  |---|---|---|
  | Lake Geneva | 0 % | 88 % |
  | Lake Baikal | 0 % | 43 % |
  | Lake Michigan | 0 % | 40 % |
  | Geirangerfjord | 0 % | 29 % |

  The sea is drawn only where that mask says water, so **today no lake and no
  river has a sea at all**.
- **Towards the poles the terrain stops at about level 8.** Deeper tiles
  answer 404, and the mask is read at about 300 m a texel.
- On sea coasts the two agree within a few percent.

Water presence is therefore an output of the model (§3), not an input.

## 2. What a model can learn, and what it cannot

- **Depth, up to the optical limit.** Depth from imagery is an established
  field: Lyzenga 1978/1985, the log-ratio of Stumpf 2003, and convolutional
  networks on RGB (MagicBathyNet 2024). The limit follows the water's
  clarity: about 20–30 m in clear water, a few metres in turbid water
  (Caballero & Stumpf 2023). Past it, depth is a class ("optically deep"),
  not a number. Our green channel is a one-band Lyzenga without the ratio
  that cancels the bottom's albedo.
- **The water's optical type.** The colour of water reduces to a hue angle and
  the Forel-Ule scale (van der Woerd & Wernand 2018), from three channels.
  That index drives the deep colour and the attenuation instead of two
  constants.
- **The water's kind**: ocean, reef or lagoon, lake, river, turbid estuary,
  ice — from the imagery, the terrain and the water mask together.
- **Not the sea state.** Swell, wind and gusts are not in a static mosaic.
  They stay host inputs, from weather data, as today (`SeaField`).

**Why not an adversarial approach.** Generative adversarial training is
unstable (Lucic et al. 2018), and the sea's shader is not differentiable,
which would leave reinforcement or a learned imitator of the renderer as the
only gradient (Ganin 2018, Shi 2019). The literature on inverse procedural
modelling regresses parameters first, then refines them by gradient through a
differentiable copy of the renderer (Hu 2019, MATch 2020, DiffProxy 2022). We
also have paired data: the real picture of the same coast. An adversarial
patch term remains at most an ablation during training.

## 3. The output contract

One field per water tile, at a fixed reference level (§5), about 20 m a
texel, after refinement (§4):

| Channel | Replaces | Encoding |
|---|---|---|
| probability of water | the terrain's `watermask` (sea only, §1) | u8 |
| depth, 0–30 m | `sea_depth_of_colour` | u8, the existing log ladder (`sea_depth_texel`) |
| probability of optically deep | `smoothstep(25, 110)` and `far` | u8 |
| attenuation k (m⁻¹) | 0.45 | u8, log |
| deep colour, linear RGB | `SeaField::DEEP` | 3 × u8 |
| kind: ocean / reef-lagoon / lake / river / turbid / ice | — | u8 |
| ice fraction, breaking zone | the surf rule, the lace | 2 × u8 |

The local colour of the shallows is still read from the imagery drawn, as
today. The sea state is still the host's (`SeaField`).

## 4. Differentiable everywhere, on an inference runtime

The model is trained in PyTorch and run by **tract**, which has no automatic
differentiation. The refinement is therefore **exported as a graph**:

1. A network predicts the fields of §3 from the imagery, the heights and the
   water mask of the tile and its margin.
2. A **twin** of the static part of `sea_compose` (body, opacity, deep
   hand-over, lighting; waves, foam and glint left out) renders the water
   those fields give, over the same imagery.
3. **K gradient steps**, unrolled, move a low-frequency correction of the
   fields towards the imagery: `p ← p − η · ∂L/∂p`. L is a light photometric
   loss plus a prior that holds `p` near the network's prediction, so that
   glint and cloud shadows do not leak into the parameters.
4. Network and unrolled steps are one static ONNX graph, converted to NNEF:
   **one file for every target**.

The gradient is taken with respect to the parameters only, never to the
network's weights, so the exported backward pass holds element-wise
operations and reductions only. Should the exporter not produce it cleanly,
the twin's adjoint is written by hand. It is short, because the twin is in
closed form, and is checked against PyTorch's autograd by finite differences.

The network is trained **through** the unrolled steps, so that it predicts a
starting point the refinement improves.

Losses that need a deep network (LPIPS, DISTS) stay at training and
validation. Their gradient on a device would cost a VGG backward pass per
tile.

## 5. Contiguous tiles

**Rule: the value on a shared edge is the same from both sides, whatever the
order the tiles were loaded in, on a viewer and in a film.**

- **A fixed reference level.**
  - The network and the refinement read the imagery at one level chosen for
    the field's resolution (z13 or z14, to settle), not at the level drawn.
  - A viewer and a film therefore compute the same fields for the same tile.
  - An acquisition seam inside a fine drape is never read.
- **Inference with a margin.**
  - The input covers the tile plus a margin at least as wide as the
    network's receptive field, and the output is cropped to the tile.
  - Two neighbours see the same context at their shared edge.
- **A refinement that does not depend on its neighbours' results.**
  - The correction lives on a coarse control grid (8 × 8 to start), solved
    over the tile and its margin.
  - It is blended with the neighbours' by a partition of unity in the
    overlap.
  - No tile reads another tile's refined result, so the order of arrival
    cannot change anything.
- **A missing neighbour** (its reference imagery not loaded yet) is stood in
  for by the tile mirrored. The tile is refined once more when the neighbour
  arrives, as `refresh_seas` already re-derives a sea.

## 6. Where it runs, and the fallback

- **Films**: tract with CUDA on the render node, inside the bake. Inference is
  deterministic, and a film's digest is unchanged from one run to the next.
- **Interactive viewers**: tract on the CPU (native and wasm, SIMD), or
  `tract-wgpu` where a GPU is available.
  - Inference runs per tile, off the render thread, with a bounded number of
    tiles per frame.
  - Results are cached per tile, and the sea stays a budgeted resource (class
    Sea).
- **Fallback**: until a tile's inference has arrived, its sea is derived by
  today's rules. The inferred fields then fade in. A host that declares no
  model gets today's sea, byte for byte.

### Measured constraint: devices

`tract-wgpu` 0.23 is built on wgpu 31, and tuile on wgpu 30. Its context is
built only on a device it requests itself (`WgpuContext::from_device` is
private). The fields are therefore read back and uploaded to tuile's device:
about 128 KiB per tile, once per tile, outside the frame.

Removing the copy needs both of:

- tuile on wgpu 31;
- a public constructor on an existing device, proposed upstream.

This revises the recommendation of `onnx-webgpu-wgpu.md` (burn-onnx on
tuile's device). That recommendation was written before `tract-wgpu`
existed, and it did not need one file to serve the CPU, wasm, mobile and
CUDA. Burn stays a yardstick.

## 7. Data

- **Inputs**, the same at training and at run time: the imagery at the
  reference level, the heights and the water mask, with the tile's margin.
- **Labels** (commercial use and training allowed; attribution recorded per
  sample):

  | Label | Sources |
  |---|---|
  | Depth | GEBCO, EMODnet, IBCSO, IBCAO, national lidar bathymetry (Litto3D, CUDEM, CoNED), swissBATHY3D, ICESat-2 ATL24, Allen Coral Atlas, HydroLAKES |
  | Kind | JRC Global Surface Water, ESA WorldCover, Allen Coral Atlas, GRWL |
  | Optical type | Forel-Ule from Sentinel-2 composites, OC-CCI |
  | Ice | OSI SAF, CCI Lakes |

  Non-commercial datasets (MagicBathyNet, S1S2-Water) and share-alike ones
  (OpenStreetMap) are left out of training.
- **Sampling** is stratified by biome, 15° latitude band, depth, turbidity
  and season. Splits are spatially held out, by block (the method of
  `lab/esrgan-aerial`).

## 8. Verification

Each claim above has a measure, run before the claim is made:

| Claim | Measure | Threshold |
|---|---|---|
| water presence | IoU against JRC occurrence ≥ 50 %, inland waters included | ≥ 0.90 |
| depth | mean absolute error on held-out blocks | ≤ 1.5 m on 0–10 m and ≤ 3 m on 10–20 m, in every biome; ≥ 40 % below the green-channel rule |
| optically deep | F1 score | ≥ 0.90 |
| kind | accuracy | ≥ 90 % overall, no class below 80 % |
| ice | IoU against OSI SAF and CCI Lakes | ≥ 0.8 |
| twin = shader | per pixel, static frame | ≤ 1/255 on 99.9 % of pixels |
| exported twin = PyTorch twin | f32 | max \|Δ\| ≤ 1e-4 |
| gradient | against finite differences | relative error ≤ 1e-3 |
| contiguous tiles | shared edges | ≤ 1 LSB on 99.9 % of texels; identical under every load order of a 5 × 5 grid |
| runtimes | parity on every target in CI | f32 max \|Δ\| ≤ 1e-4; f16 ≥ 45 dB |
| cost | per tile, refinement included | ≤ 3.5 GFLOP; wasm, one thread ≤ 250 ms |
| no regression | a host with no model | byte-identical frames |
| quality | blind two-alternative rating on 40 reference sites | new preferred ≥ 70 % overall and ≥ 60 % per biome |

## 9. Open questions

- The reference level: z13 or z14.
- K and the control grid's size: a trade of quality against latency, settled
  on the measured latencies.
- `tract-wgpu` is alpha: which nodes of the unrolled graph fall back to the
  CPU (`uncovered_ops`). In a browser, a fallback in the middle of a graph
  needs JSPI.
- tract's CUDA backend requires CUDA 13 on the render node.
- What learning cannot fix: moiré at mid distance, tiles evicted under budget
  pressure, and foam. These belong to the shader and the budget, and are
  sorted out first, on the reference sites.
