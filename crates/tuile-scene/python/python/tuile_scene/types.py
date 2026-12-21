# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) lapoule.dev
#
# GENERATED from the Rust model: the types of crates/tuile-scene, through
# their specta derive (feature `types`). Do not edit: change the model and run
#   TUILE_SCENE_WRITE_TYPES=1 cargo test -p tuile-scene --features types --test types

from __future__ import annotations

from typing import Literal

from typing_extensions import NotRequired, TypeAlias, TypedDict


Colour: TypeAlias = str | tuple[float, float, float, float]
"""
A colour (section 4, "Values"): a hex string is sRGB, as every design
tool writes it; four numbers are linear red, green, blue and alpha.

- ``str``: `#rrggbb`, sRGB.

- ``tuple[float, float, float, float]``: `[r, g, b, a]`, linear; each channel at least zero, alpha at most one.
"""


Arg: TypeAlias = bool | float | str | Colour
"""
An argument given to a module's parameter: a literal of its type.
"""


Interface: TypeAlias = Literal['scalar-signal', 'pose-signal', 'constraint', 'layer', 'surface', 'medium', 'air', 'body', 'backdrop', 'format', 'provider', 'scale']
"""
The language's extension interfaces (section 5b, "The extension
interfaces").
"""


class ModuleSource(TypedDict, closed=True):
    """
    Where a module's bytes come from.
    """
    url: str
    """
    The address the module is fetched from. Its content is pinned by the
    declaration's digest, so the address may change and the scene not.
    """


ParamType: TypeAlias = Literal['number', 'angle', 'point', 'pose', 'colour', 'text', 'bool']
"""
The type of a module's parameter: the language's value types (section
4, "Values").
"""


Module = TypedDict(
    'Module',
    {
        'from': ModuleSource,
        'digest': str,
        'implements': Interface,
        'params': NotRequired[dict[str, ParamType]],
    },
    closed=True,
)
"""
A module: sandboxed code that implements one extension interface,
named by its digest.
"""


Brought = TypedDict(
    'Brought',
    {
        'module': Module,
        'with': NotRequired[dict[str, Arg]],
    },
    closed=True,
)
"""
Something an author brings in place of a shipped part: a module and
the arguments it is called with.
"""


class KeysNumber(TypedDict, closed=True):
    """
    The `keys` operator: `[time, value]` pairs, times strictly increasing,
    at least one.
    """
    keys: list[tuple[float, float]]
    """
    `[time, value]` pairs: seconds on the part's clock, then the value.
    """


ExprNumber: TypeAlias = float | KeysNumber
"""
A property's value: a constant, or a function of the part's clock.

- ``float``: A literal.

- ``KeysNumber``: `{ keys: [[time, value], …] }`.
"""


class Haze(TypedDict, closed=True):
    """
    A layer of haze and where it ends.
    """
    density: ExprNumber
    """
    How thick, at least zero. The design gives it no unit yet.
    """
    top_m: ExprNumber
    """
    The height its top stands at, in metres.
    """


Preset: TypeAlias = Literal['clear', 'hazy']
"""
A shipped atmosphere, by name: a partial overlay of the defaults, as
the calibration file's `[[preset]]` entries are.

- ``Literal['clear']``: After rain, all but free of aerosols: the engine's `AtmosphereParams::clear`.

- ``Literal['hazy']``: A hazy summer's day: the engine's `AtmosphereParams::hazy`.
"""


Switch: TypeAlias = Literal['on', 'off']
"""
`on` or `off`. Written as the words: the profile reads `on` and `off`
as strings, never as booleans.
"""


class Towns(TypedDict, closed=True):
    """
    The lights of towns at night.
    """
    glow: ExprNumber
    """
    How bright, at least zero.
    """


class Air(TypedDict, closed=True):
    """
    An air.
    """
    use: NotRequired[Preset]
    """
    A shipped atmosphere the rest overrides.
    """
    clarity: NotRequired[ExprNumber]
    """
    1: after rain; 0: a hazy summer afternoon. The aerosols' amount, in
    words an author tunes.
    """
    haze: NotRequired[Haze]
    refraction: NotRequired[Switch]
    """
    Whether the air lifts what is near the horizon.
    """
    aerial_perspective: NotRequired[Switch]
    """
    Whether distance fades and tints the ground.
    """
    towns: NotRequired[Towns]
    medium: NotRequired[Brought]
    """
    The author's own composition of the air, given by a module
    implementing `medium`.
    """
    air: NotRequired[Brought]
    """
    The author's own air, whole, given by a module implementing `air`.
    """


At: TypeAlias = str
"""
The scene's date at the first picture.
"""


Off: TypeAlias = Literal['off']
"""
The word `off`.
"""


Atmosphere: TypeAlias = Off | Air
"""
`atmosphere`: `off`, or an air.

- ``Off``: No air: a globe in space light.
"""


Auto: TypeAlias = Literal['auto']
"""
The word `auto`.
"""


BroughtBody = TypedDict(
    'BroughtBody',
    {
        'name': str,
        'module': Module,
        'with': NotRequired[dict[str, Arg]],
    },
    closed=True,
)
"""
A body of the author's given by a module implementing `body`.
"""


Degrees: TypeAlias = float
"""
An angle in degrees: any finite number, read modulo a turn, interpolated
the short way round.
"""


class KeysAngle(TypedDict, closed=True):
    """
    The `keys` operator: `[time, value]` pairs, times strictly increasing,
    at least one.
    """
    keys: list[tuple[float, Degrees]]
    """
    `[time, value]` pairs: seconds on the part's clock, then the value.
    """


ExprAngle: TypeAlias = Degrees | KeysAngle
"""
A property's value: a constant, or a function of the part's clock.

- ``Degrees``: A literal.

- ``KeysAngle``: `{ keys: [[time, value], …] }`.
"""


class Direction(TypedDict, closed=True):
    """
    A true direction in the sky, each angle an expression of scene time.
    """
    azimuth_deg: ExprAngle
    """
    Degrees clockwise from true north.
    """
    elevation_deg: ExprNumber
    """
    Degrees above the true horizon, -90 to 90.
    """


class ConstantBody(TypedDict, closed=True):
    """
    A body of the author's that answers where it is, how large and how
    bright, and never moves with the date unless its expressions do.
    """
    name: str
    direction: Direction
    radiance: ExprNumber
    """
    Its brightness, at least zero. The design gives it no unit yet.
    """
    colour: Colour
    size_deg: ExprNumber
    """
    Its apparent diameter, in degrees: more than zero, at most 180.
    """


Body: TypeAlias = ConstantBody | BroughtBody
"""
A body beyond the Sun, the Moon and the stars.
"""


Daylight: TypeAlias = Literal['daylight']
"""
The word `daylight`.
"""


Exposure: TypeAlias = Auto | ExprNumber
"""
The exposure: the engine's own, or stops of the look's.

- ``Auto``: The engine's own: its default stops and its camera's response to the light.

- ``ExprNumber``: The look's stops, before the camera's response to the light (see the crate's README: the design reads a number as a fixed exposure, the engine as stops added to its own).
"""


GroundLight: TypeAlias = Literal['lit', 'flat']
"""
How the ground is lit.

- ``Literal['lit']``: Lit by the sun and the sky.

- ``Literal['flat']``: Flat, as the pictures are.
"""


WhiteBalance: TypeAlias = Daylight | tuple[float, float, float]
"""
The white balance, under the camera's own adaptation to the light.

- ``Daylight``: No correction of the look's: the engine's default, gains of one.

- ``tuple[float, float, float]``: Linear gains, red, green, blue, each more than zero.
"""


class Look(TypedDict, closed=True):
    """
    `look`.
    """
    exposure_ev: NotRequired[Exposure]
    contrast: NotRequired[ExprNumber]
    """
    A power on the picture's luminance about middle grey.
    """
    saturation: NotRequired[ExprNumber]
    """
    The picture's saturation.
    """
    white_balance: NotRequired[WhiteBalance]
    ground: NotRequired[GroundLight]


Ephemeris: TypeAlias = Literal['real', 'off']
"""
`real` or `off`.

- ``Literal['real']``: Where the body stands at the scene's date, by the engine's ephemerides.

- ``Literal['off']``: No such body in the sky.
"""


Sun: TypeAlias = Ephemeris | Direction
"""
The Sun: real, off, or set by hand.

- ``Direction``: Set by hand: a direction that does not follow the date.
"""


class Sky(TypedDict, closed=True):
    """
    `sky`.
    """
    sun: NotRequired[Sun]
    """
    The Sun: `real` by default.
    """
    moon: NotRequired[Ephemeris]
    """
    The Moon: `real` by default when the Sun is real; `off` by default
    when the Sun is set by hand or off — a document that sets the Sun by
    hand keeps a Moon only if it sets that too.
    """
    stars: NotRequired[Switch]
    """
    The shipped star catalogue: `on` by default, `off` by default when a
    backdrop replaces it.
    """
    bodies: NotRequired[list[Body]]
    """
    Bodies the author adds, each under its own name.
    """
    backdrop: NotRequired[Brought]
    """
    What arrives from beyond the air where no body is, brought by the
    author in place of the stars.
    """


class Time(TypedDict, closed=True):
    """
    `time`: the scene's clock. This version reads its date, `at`.
    """
    at: NotRequired[At]
    """
    The scene's date at the first picture; `now` by default.
    """


class Document(TypedDict, closed=True):
    """
    A scene document: the root, with the parts this version reads.

    Read it from either notation ([`crate::from_json`], [`crate::from_yaml`])
    or from a tree ([`Document::from_value`]); every refusal is a
    [`SceneError`] naming its node.
    """
    scene: int
    """
    The language's version: 0.
    """
    time: NotRequired[Time]
    sky: NotRequired[Sky]
    atmosphere: NotRequired[Atmosphere]
    look: NotRequired[Look]
