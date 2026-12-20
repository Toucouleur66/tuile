# 21 — Sky, sun and Moon that follow the clock

Status: implemented (`tuile-atmosphere`, `tuile-film-gpu`, `tuile-tape`,
`tuile-film-native`). Builds on the Hillaire 2020 atmosphere of
`docs/19-sky-atmosphere.md`.

## What a frame is lit by

A frame's light is a function of its instant and of where its camera is,
never of the wall clock nor of rendered pixels:

- **Sun** — NREL SPA (`solar-positioning`), `Sun::seen_from`.
- **Moon** — Meeus ch. 47 (ELP-2000/82 truncated, 10″) through the `astro`
  crate, `Moon::seen_from`: topocentric direction (parallax up to 1° comes
  from the geometry), distance, angular radius, phase angle, illuminated
  fraction. Its light outside the air follows Allen's magnitude law
  (`moon_irradiance`: 2.5·10⁻⁶ of the sun at full, ≈0.3 lx).
- **Stars** — procedural (one star a cell of a cube on the celestial
  sphere, magnitudes drawn so that the sky holds about 5 000 stars brighter
  than magnitude 6), turned by Greenwich apparent sidereal time
  (`celestial_to_ecef`). Not a catalogue: no constellation is real.

`ReferenceIllumination` carries `moon: Option<Moonlight>` beside the sun:
`to_moon_ecef`, `phase_angle`, `angular_radius` (what a host stores per
frame) and `moon_rgb` (worked out by the atmosphere). `FrameLight::instant`
states the frame's instant; a renderer given an instant and no Moon places
the Moon from the frame's own eye.

## The atmosphere, per light and per fragment

- Two lights march through one air: the sun and the Moon, each with its own
  sky-view table (per unit of its own light), the Moon's scaled by its
  strength. The moonlit sky is the sunlit sky's shape, dimmed.
- Ground is lit **where it is**: each fragment reads its own sun and Moon
  through the transmittance table and its own sky through a level-ground
  irradiance table (256 × 16, sun zenith cosine × height), the frame's L1
  harmonic scaled by the fragment's level sky against the frame's. A
  terminator a frame shows falls on the ground where it is.
- From above the top of the air (100 km) every march starts where the ray
  enters it; a ray that misses it gathers nothing. The sky-view table is
  used up to the top of the air; above it the sky is marched per pixel —
  the limb is a band a few degrees thick that no table row can hold.
- The air between eye and ground takes 24 steps bunched towards the ground
  once the eye is over 10 km: the dense air is at the end of a long path.
- The air reads the ground **the mesh means**, not the flat triangle drawn.
  A triangle between three vertices on the ground is a chord: inside a
  facet of 5° (the first levels of tiles, which a zoom-out draws) it lies
  up to 12 km under that ground. The air, the ground's own light and the
  veil's bound are read at the drawn point raised by how far the triangle
  lies under its vertices' heights carried across it; shadows, towns and
  the probe of holes keep the drawn point. Read at the chord, a sea seen
  from orbit had a blotch of haze in each facet and a darker lattice
  through its vertices (video-54's last seconds). The look's closed-form
  haze reads the same point; the viewer's air reads the vertices' heights
  as the rasteriser carries them across the triangle. Where triangles are
  a kilometre across the two agree to four centimetres, and near ground is
  drawn as it was (`tuile-film-gpu/tests/coarse_ground.rs`).
- All atmosphere tables are 32-bit floats read by a hand-written bilinear:
  a night is ten orders of magnitude under a day, below what half floats
  hold. Lights are pre-exposed into the HDR target for the same reason.

## Exposure, white balance and night

- A camera meters a 24 × 14 grid of rays across its view: ground points by
  the light on them seen through the air, sky by the light that would make
  middle-grey ground as bright; space past the air is not metered.
- `shown_ev`: one smooth curve from noon to the darkest night. Brighter
  than daylight: three quarters made up. Dimmer: `−3·log₂(1 + |ev|/17.3)` —
  sunset about 1.7 stops under noon, civil dusk 2.7, full Moon 3.1, a
  moonless night 4. No cap, no step, nothing to pump about.
- White balance: 0.35 of the way (a golden hour stays golden) to the metered light's white, blended
  towards a warm white as night falls — the picture goes blue, as the
  dark-adapted eye sees it.
- Night floor: a clear moonless night's starlight and airglow (2·10⁻⁸ of
  daylight, ≈0.002 lx) on all ground. Where the camera is exposed for
  brighter ground in the same frame (a night side beside a day side), no
  ground and no sky — space included — is drawn darker than a sixteenth of
  noon. Never black.

## Discs, glare, veil and towns

- **Discs.** `Look::sun_scale` and `Look::moon_scale` draw the sun's and
  the Moon's discs that many times their size, each keeping its own
  radiance, limb and phase. 1 is the sky as it is (half a degree); the
  time-lapse films use 3 and 5.
- **Refraction.** The air bends a line of sight through its own density
  (`refraction.rs`: Bouguer's invariant traced in f64 for the eye's
  height, tabulated by apparent elevation, held to Bennett and
  Sæmundsson at sea level). The discs and the stars are drawn where their
  light comes from, dimmed by the air along the line of sight: a disc at
  the horizon lifted about half a degree and flattened, the glare about
  where it is seen. The light on the ground and in the air keeps the
  sun's true direction.
- **The Moon's disc.** Lit by Akimov's disk function in its phase (no
  limb darkening at full, a wide fade into the terminator), its light the
  published magnitude law spread by it; earthshine on its night side from
  the Earth's geometric albedo and phase (`moon_light.rs`). Its
  orientation is the IAU rotation model's (`ecef_to_moon`): the bright
  limb's and the pole's position angles and the librations agree with JPL
  Horizons. A disc a few pixels across is drawn as an image about the
  centre of its light, as long and as wide as that light — a crescent's
  on its sunward limb — cut at two and a half deviations, so that a disc
  thousands of times white does not spread into a plate.
- **The Moon's colour.** Its reflectance rises towards the red: from the
  colour indices, B−V 0.92 against the sun's 0.65 and V−R 0.48 against
  0.36, its light is the sun's times red 1.107, green 0.991, blue 0.773
  at the sun's luminance (`moon::moon_colour`, the uniform's
  `moon_colour`). Its strength stays its luminance; its colour rides on
  it wherever it lights — its disc, the air, the ground, the frame's
  light and meter, the lens's glare.
- **The Moon's surface.** Its albedo and relief at four cells a degree
  (`moon_surface.rs`, the table `moon.surface`): the albedo from the
  LROC Wide Angle Camera's Hapke-normalised 566 nm mosaic (Sato et al.
  2014, 2017), with the LOLA 1064 nm albedo (Lemelin et al. 2016) scaled
  onto it beyond 70° of latitude; the relief from the LOLA shape map
  LDEM_4. Rebuilt from the public archive by `scripts/moon-surface.py`,
  whose inputs are named by product id and SHA-256; credits in `NOTICE`.
  The albedo is held to 256 levels a geometric step apart (under half a
  percent off) and the heights to two metres, each row stored as
  differences along it so that a transport's compression finds what
  repeats: 3.1 MB in the binary, 1.9 MB of it under gzip.
  Each point of the disc is lit by Akimov's law at its own facing, the
  relief tilting it, times its albedo over the near side's mean; the
  earthshine takes the albedo too, so the maria show on the night side.
  The disc's total light stays the published law's. A cell is 7.6 km of
  the Moon's equator: the maria, the rays, the basins and the large
  craters' walls are there, nothing under some fifteen kilometres — no
  rilles, no small craters, no valleys — and the relief shades but casts
  no shadows.
- **Glare.** `Look::glare` (1 by default; 0 for none) spreads a disc's
  light by a camera point-spread function: two normalised Lorentzian rings
  (4 % of the light in a 1.5° core, 1 % in an 8° halo) and a faint
  six-pointed star, the same for every source. It is an energy-conserving
  convolution of a point source, computed analytically per pixel. It is
  hidden where ground stands before the disc. The meter reads the air,
  never the discs: the exposure does not crash when the sun is in frame.
- **Veil.** The air's light between eye and ground is drawn whole: the
  physics, by default. A bound stays specifiable (`TUILE_AIR_VEIL_BOUND`,
  `TUILE_AIR_VEIL_RELEASE`, `tuile_atmosphere::veil`): the veil held softly
  under `B` times the light of ground of a tenth's reflectance where the
  ground is seen, and let go by `1 - T^p` as the air hides it. The bound
  was a photographer's choice: at twilight it kept the relief under air
  still lit high above. It compensated no missing term of the model.
  Fitted against Koschmieder's contrast transmittance (a dark object's
  contrast against the horizon sky falls as `C0 T`) and against the edges
  a bound draws at depth steps (a ridge before a plain or another ridge,
  at the same angle), the bound goes to none and the release is not
  identified: every bound in the family cuts ridges out against the haze
  behind them, by 1.6 (a bound of 100 let go fast) to 8 (a bound of six
  never let go) in log of contrast the air does not make. Successive
  ridges fade into the sky's colour, each farther one paler, and the far
  ground merges with the horizon. How twilight relief reads is the
  exposure's matter, not the air's.
- **Towns.** With night lights, NASA's Black Marble lights towns as the
  ground's own light falls. It is a layer of the tile store like any
  source's (`asset-1000000201`, geographic grid, tiles of 320), declared
  with its licence and credit. At level `L` of the store's grid a texel is
  the source's own at its level `L` (0.5625° / 2^L), so a tile is the
  source's texels cut out, never resampled; the source serves levels 0 to
  7 (its `500m` tile matrix set), level 7 about 490 m a texel.
  - The whole Earth's coarse picture is level 3 (sixteen by eight tiles,
    about 8 km a texel), over the tiles any camera of the tape can see.
  - Over the film's ground, a **window** at a finer level: the finest a
    camera of the film resolves (its pixel's ground straight below against
    a level's texel), whose window over all the ground the cameras can see
    fits the spec's budget (`NightSpec::texels`, `--night-texels`, 16 Mi
    texels by default). The window holds only the ground a camera sees
    where a texel of its level spans a pixel or more: a 4K camera 100 km
    up reads level 7, 400 km up level 6 (level 7 there takes about 19 Mi);
    a film from far enough that no pixel resolves finer than level 3 has no
    window and reads what it always read.

  The bake and the render work the plan out by the same function
  (`tuile_bake::open::night_plan`) from the film's cameras: the bake writes
  its tiles through the store's writer, the pack names the layer
  (`night_layer`), the render reads them back through the store's reader
  into one texture, the coarse picture with the window under it. A coarse
  tile the store does not hold is dark (no camera sees it); a window tile
  it does not hold is the coarse picture's there, never a hole. The shader
  blends the window into the coarse picture over the coarse picture's last
  texel inside the window's edge: no seam. The film's interactive viewer
  does not draw them yet: that needs an emissive layer in its drape.

  How a town is drawn (`tuile_atmosphere::towns`, the shader's
  `town_light`), both parts continuous, both the look's (`TownLook`):
  - **Passage.** Towns come on as the ground's own light — its sun, Moon
    and sky, before the least light's clamp — falls towards the night
    floor: a smoothstep over the stops between the two, which are
    pre-exposed alike, so that the passage sits at one place on the globe
    whatever the exposure. Centred 15 stops over the floor, 6 wide: fully
    on by the end of civil twilight (about 12 stops), gone before the sun
    reaches the ground (19 stops). A frame exposed for the day draws no
    town on its sunlit side.
  - **Level.** The brightest town is 0.8 of the frame's least light, or a
    display level of the look's own where that is brighter (`--town-level`,
    none by default): a smooth maximum, exactly the larger away from where
    they meet, with no crease where they do (`--town-level-rounding`, the
    rounding's width as a share of the level, one by default).
  - **Colour and decode.** A town's colour temperature
    (`--town-colour-kelvin`, 4130 K by default: a black body's colour
    against the sun's white, its largest channel one — 1, 0.772, 0.500, a
    warm white) and the exponent that takes the night map's stored value back
    to light (`--town-lights-exponent`, by default the sRGB reference
    display's 2.2).
  - **On the ground.** The towns' light lights the ground; it is not laid
    over it. What `town_light` gives is the light ground of a tenth's
    reflectance shows under it (the level's own reference, the same tenth
    the night floor and the veil's bound take); a ground point shows its
    own share, its imagery's reflectance over that tenth
    (`towns::town_on_ground`, the shader's twin). Streets and roofs come out
    lit and fields and water darker, so a town reads as lit ground. The
    night map is coarse: about 490 m a texel at its finest, and its urban
    cores sit at the map's top value. Laid over the ground as one colour,
    it drew an agglomeration as a flat sheet that hid the ground's detail.
    The share is the point's alone: nothing else in the frame moves it.

  Every number of the drawing is a field of `TownLook`, each with a flag
  of the film command; the defaults are `tuile_atmosphere::towns`'s
  `DEFAULT_TOWN_*`, and the defaults name a film as it was named before
  the fields existed.

## Ground imagery

The day ground is any imagery layer of the store. With an ion token,
`--imagery 2` (the default) drapes Bing Aerial over ion's relief.
`--imagery 1000000101` drapes NASA's Blue Marble: Next Generation (public
domain, about 600 m a pixel) over the same relief: only the imagery
differs. Each is kept in the store as its own layer, with its licence.
`--ground open-earth` takes Blue Marble over the bare ellipsoid and needs no
token.

## Time-lapses

`tuile-film-timelapse <tape> key=value…` writes the cameras of one generic
time-lapse and the frames' instants, as a versioned `/clock` record in the
tape itself. Its parameters are:

- place and height, start and duration, film length and fps;
- the camera's frame (`earth` or `inertial`);
- its motion (`spin=<turns>`, `track=sun-moon` or a held heading);
- pitch and its swing, and the vertical field of view.

`track=sun-moon` turns the camera to the sun by day and through twilight
and to the Moon at night, raised to keep it in frame with ground below.
The tape asks a `Sky` trait for the bodies; the ephemerides answer from
`tuile-film-native`.

`tuile-film-produce` reads the instants from the tape (`--clock` overrides
them). A frame's light comes from one path: the host's
(`Overlays::light`), else the tape's instant, else the look's. A film
under a physical atmosphere with neither instants nor a sun placed by hand
is refused.

`--ground ion|open-earth|empty` chooses the ground:

- `ion`: Cesium World Terrain and Bing Aerial;
- `open-earth`: the ellipsoid draped with NASA's Blue Marble, no token;
- `empty`: no ground, two root tiles of no triangle, baked through the
  same stages, only under `--atmosphere`.

A camera held to the stars (`frame=inertial`) sees the Earth turn beneath
it, but the sun does not move in its sky: the terminator stays put in the
picture and nothing rises or sets but the Moon. Sunrises and sunsets over
the limb want a camera held to the Earth.

## Not done

- Refraction of the light on the ground and in the air (the sun lights
  them from its true direction).
- The Moon's surface finer than four cells a degree, and the shadows its
  relief casts along the terminator.
- A real star catalogue; planets.
- The aerial perspective's shadowing by terrain (no crepuscular rays).
