// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev
//
// GENERATED from the Rust model: the types of crates/tuile-scene, through
// their specta derive (feature `types`). Do not edit: change the model and run
//   TUILE_SCENE_WRITE_TYPES=1 cargo test -p tuile-scene --features types --test types

/**
 * An air.
 */
export type Air = {
  /**
   * A shipped atmosphere the rest overrides.
   */
  use?: Preset;
  /**
   * 1: after rain; 0: a hazy summer afternoon. The aerosols' amount, in
   * words an author tunes.
   */
  clarity?: ExprNumber;
  haze?: Haze;
  /**
   * Whether the air lifts what is near the horizon.
   */
  refraction?: Switch;
  /**
   * Whether distance fades and tints the ground.
   */
  aerial_perspective?: Switch;
  towns?: Towns;
  /**
   * The author's own composition of the air, given by a module
   * implementing `medium`.
   */
  medium?: Brought;
  /**
   * The author's own air, whole, given by a module implementing `air`.
   */
  air?: Brought;
};

/**
 * An argument given to a module's parameter: a literal of its type.
 */
export type Arg = boolean | number | string | Colour;

/**
 * The scene's date at the first picture.
 */
export type At = string;

/**
 * `atmosphere`: `off`, or an air.
 */
export type Atmosphere =
  /**
   * No air: a globe in space light.
   */
  | Off
  | Air;

/**
 * The word `auto`.
 */
export type Auto = "auto";

/**
 * A body beyond the Sun, the Moon and the stars.
 */
export type Body = ConstantBody | BroughtBody;

/**
 * Something an author brings in place of a shipped part: a module and
 * the arguments it is called with.
 */
export type Brought = {
  module: Module;
  /**
   * Arguments, by parameter name; each names a declared parameter.
   */
  with?: { [key: string]: Arg };
};

/**
 * A body of the author's given by a module implementing `body`.
 */
export type BroughtBody = {
  name: string;
  module: Module;
  /**
   * Arguments, by parameter name; each names a declared parameter.
   */
  with?: { [key: string]: Arg };
};

/**
 * A colour (section 4, "Values"): a hex string is sRGB, as every design
 * tool writes it; four numbers are linear red, green, blue and alpha.
 */
export type Colour =
  /**
   * `#rrggbb`, sRGB.
   */
  | string
  /**
   * `[r, g, b, a]`, linear; each channel at least zero, alpha at most one.
   */
  | [number, number, number, number];

/**
 * A body of the author's that answers where it is, how large and how
 * bright, and never moves with the date unless its expressions do.
 */
export type ConstantBody = {
  name: string;
  direction: Direction;
  /**
   * Its brightness, at least zero. The design gives it no unit yet.
   */
  radiance: ExprNumber;
  colour: Colour;
  /**
   * Its apparent diameter, in degrees: more than zero, at most 180.
   */
  size_deg: ExprNumber;
};

/**
 * The word `daylight`.
 */
export type Daylight = "daylight";

/**
 * An angle in degrees: any finite number, read modulo a turn, interpolated
 * the short way round.
 */
export type Degrees = number;

/**
 * A true direction in the sky, each angle an expression of scene time.
 */
export type Direction = {
  /**
   * Degrees clockwise from true north.
   */
  azimuth_deg: ExprAngle;
  /**
   * Degrees above the true horizon, -90 to 90.
   */
  elevation_deg: ExprNumber;
};

/**
 * A scene document: the root, with the parts this version reads.
 *
 * Read it from either notation ([`crate::from_json`], [`crate::from_yaml`])
 * or from a tree ([`Document::from_value`]); every refusal is a
 * [`SceneError`] naming its node.
 */
export type Document = {
  /**
   * The language's version: 0.
   */
  scene: number;
  time?: Time;
  sky?: Sky;
  atmosphere?: Atmosphere;
  look?: Look;
};

/**
 * `real` or `off`.
 */
export type Ephemeris =
  /**
   * Where the body stands at the scene's date, by the engine's
   * ephemerides.
   */
  | "real"
  /**
   * No such body in the sky.
   */
  | "off";

/**
 * The exposure: the engine's own, or stops of the look's.
 */
export type Exposure =
  /**
   * The engine's own: its default stops and its camera's response to
   * the light.
   */
  | Auto
  /**
   * The look's stops, before the camera's response to the light (see
   * the crate's README: the design reads a number as a fixed exposure,
   * the engine as stops added to its own).
   */
  | ExprNumber;

/**
 * A property's value: a constant, or a function of the part's clock.
 */
export type ExprAngle =
  /**
   * A literal.
   */
  | Degrees
  /**
   * `{ keys: [[time, value], …] }`.
   */
  | KeysAngle;

/**
 * A property's value: a constant, or a function of the part's clock.
 */
export type ExprNumber =
  /**
   * A literal.
   */
  | number
  /**
   * `{ keys: [[time, value], …] }`.
   */
  | KeysNumber;

/**
 * How the ground is lit.
 */
export type GroundLight =
  /**
   * Lit by the sun and the sky.
   */
  | "lit"
  /**
   * Flat, as the pictures are.
   */
  | "flat";

/**
 * A layer of haze and where it ends.
 */
export type Haze = {
  /**
   * How thick, at least zero. The design gives it no unit yet.
   */
  density: ExprNumber;
  /**
   * The height its top stands at, in metres.
   */
  top_m: ExprNumber;
};

/**
 * The language's extension interfaces (section 5b, "The extension
 * interfaces").
 */
export type Interface = "scalar-signal" | "pose-signal" | "constraint" | "layer" | "surface" | "medium" | "air" | "body" | "backdrop" | "format" | "provider" | "scale";

/**
 * The `keys` operator: `[time, value]` pairs, times strictly increasing,
 * at least one.
 */
export type KeysAngle = {
  /**
   * `[time, value]` pairs: seconds on the part's clock, then the value.
   */
  keys: [number, Degrees][];
};

/**
 * The `keys` operator: `[time, value]` pairs, times strictly increasing,
 * at least one.
 */
export type KeysNumber = {
  /**
   * `[time, value]` pairs: seconds on the part's clock, then the value.
   */
  keys: [number, number][];
};

/**
 * `look`.
 */
export type Look = {
  exposure_ev?: Exposure;
  /**
   * A power on the picture's luminance about middle grey.
   */
  contrast?: ExprNumber;
  /**
   * The picture's saturation.
   */
  saturation?: ExprNumber;
  white_balance?: WhiteBalance;
  ground?: GroundLight;
};

/**
 * A module: sandboxed code that implements one extension interface,
 * named by its digest.
 */
export type Module = {
  from: ModuleSource;
  /**
   * `sha256:` and 64 lowercase hexadecimal digits: the module's bytes.
   */
  digest: string;
  /**
   * The interface it implements, which must be the one its place takes.
   */
  implements: Interface;
  /**
   * The parameters it takes, by name.
   */
  params?: { [key: string]: ParamType };
};

/**
 * Where a module's bytes come from.
 */
export type ModuleSource = {
  /**
   * The address the module is fetched from. Its content is pinned by the
   * declaration's digest, so the address may change and the scene not.
   */
  url: string;
};

/**
 * The word `off`.
 */
export type Off = "off";

/**
 * The type of a module's parameter: the language's value types (section
 * 4, "Values").
 */
export type ParamType = "number" | "angle" | "point" | "pose" | "colour" | "text" | "bool";

/**
 * A shipped atmosphere, by name: a partial overlay of the defaults, as
 * the calibration file's `[[preset]]` entries are.
 */
export type Preset =
  /**
   * After rain, all but free of aerosols: the engine's
   * `AtmosphereParams::clear`.
   */
  | "clear"
  /**
   * A hazy summer's day: the engine's `AtmosphereParams::hazy`.
   */
  | "hazy";

/**
 * `sky`.
 */
export type Sky = {
  /**
   * The Sun: `real` by default.
   */
  sun?: Sun;
  /**
   * The Moon: `real` by default when the Sun is real; `off` by default
   * when the Sun is set by hand or off — a document that sets the Sun by
   * hand keeps a Moon only if it sets that too.
   */
  moon?: Ephemeris;
  /**
   * The shipped star catalogue: `on` by default, `off` by default when a
   * backdrop replaces it.
   */
  stars?: Switch;
  /**
   * Bodies the author adds, each under its own name.
   */
  bodies?: Body[];
  /**
   * What arrives from beyond the air where no body is, brought by the
   * author in place of the stars.
   */
  backdrop?: Brought;
};

/**
 * The Sun: real, off, or set by hand.
 */
export type Sun =
  | Ephemeris
  /**
   * Set by hand: a direction that does not follow the date.
   */
  | Direction;

/**
 * `on` or `off`. Written as the words: the profile reads `on` and `off`
 * as strings, never as booleans.
 */
export type Switch = "on" | "off";

/**
 * `time`: the scene's clock. This version reads its date, `at`.
 */
export type Time = {
  /**
   * The scene's date at the first picture; `now` by default.
   */
  at?: At;
};

/**
 * The lights of towns at night.
 */
export type Towns = {
  /**
   * How bright, at least zero.
   */
  glow: ExprNumber;
};

/**
 * The white balance, under the camera's own adaptation to the light.
 */
export type WhiteBalance =
  /**
   * No correction of the look's: the engine's default, gains of one.
   */
  | Daylight
  /**
   * Linear gains, red, green, blue, each more than zero.
   */
  | [number, number, number];
