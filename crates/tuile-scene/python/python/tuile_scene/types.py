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


Ease: TypeAlias = Literal['linear', 'smooth', 'pass', 'step']
"""
How a key's value leaves it for the next key's.

- ``Literal['linear']``: At a constant rate: the speed changes at once at each key. The ease of a key that writes none.

- ``Literal['smooth']``: Starts at rest and comes to rest at the next key (a cubic with no slope at either end).

- ``Literal['pass']``: Through the key without stopping: a monotone cubic (Fritsch and Carlson, 1980), whose speed carries across a key between two `pass` stretches and whose value never leaves the interval between two neighbouring keys. A key that is not between two `pass` stretches, and the first and the last key, are passed at rest.

- ``Literal['step']``: Holds the key's value and cuts to the next one at its time.
"""


KeyNumber: TypeAlias = tuple[float, float] | tuple[float, float, Ease]
"""
One key: `[time, value]`, or `[time, value, ease]`.

- ``tuple[float, float]``: `[time, value]`: seconds on the part's clock, then the value, left linearly for the next key.

- ``tuple[float, float, Ease]``: `[time, value, ease]`: the value, left for the next key as the ease says.
"""


class KeysNumber(TypedDict, closed=True):
    """
    The `keys` operator: keys whose times strictly increase, at least one.
    """
    keys: list[KeyNumber]
    """
    `[time, value]` or `[time, value, ease]`: seconds on the part's
    clock, the value, and how it leaves for the next key (`linear` when
    none is written).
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


class AlongMetres(TypedDict, closed=True):
    """
    `{ along_m: … }`.
    """
    along_m: float
    """
    Metres from the line's start, along it.
    """


Along: TypeAlias = float | AlongMetres
"""
Where along a line: a share of its length, or metres from its start.

- ``float``: From 0, the line's start, to 1, its end.

- ``AlongMetres``: `{ along_m: … }`: metres from the start, along the line.
"""


class AssetService(TypedDict, closed=True):
    """
    An asset of an asset service: the service by the name the host gave it
    (its address, account and credential are the host's configuration,
    never the document's), and the asset's number in it.
    """
    service: str
    """
    The service, by the host's name for it: `[A-Za-z0-9._-]`.
    """
    asset: int
    """
    The asset's number in that service, at least 1.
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


KeyAngle: TypeAlias = tuple[float, Degrees] | tuple[float, Degrees, Ease]
"""
One key: `[time, value]`, or `[time, value, ease]`.

- ``tuple[float, Degrees]``: `[time, value]`: seconds on the part's clock, then the value, left linearly for the next key.

- ``tuple[float, Degrees, Ease]``: `[time, value, ease]`: the value, left for the next key as the ease says.
"""


class KeysAngle(TypedDict, closed=True):
    """
    The `keys` operator: keys whose times strictly increase, at least one.
    """
    keys: list[KeyAngle]
    """
    `[time, value]` or `[time, value, ease]`: seconds on the part's
    clock, the value, and how it leaves for the next key (`linear` when
    none is written).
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


Subject: TypeAlias = Literal['subject']
"""
The word `subject`.
"""


class Place(TypedDict, closed=True):
    """
    A place: WGS 84 longitude and latitude in degrees, and a height in
    metres above the ellipsoid.
    """
    lon: float
    """
    Degrees, east positive, -180 to 180.
    """
    lat: float
    """
    Degrees, north positive, -90 to 90.
    """
    height_m: float
    """
    Metres above the WGS 84 ellipsoid. Not above the ground: the relief
    is a source, not known when the document is read.
    """


KeyPlace: TypeAlias = tuple[float, Place] | tuple[float, Place, Ease]
"""
One key: `[time, value]`, or `[time, value, ease]`.

- ``tuple[float, Place]``: `[time, value]`: seconds on the part's clock, then the value, left linearly for the next key.

- ``tuple[float, Place, Ease]``: `[time, value, ease]`: the value, left for the next key as the ease says.
"""


class KeysPlace(TypedDict, closed=True):
    """
    The `keys` operator: keys whose times strictly increase, at least one.
    """
    keys: list[KeyPlace]
    """
    `[time, value]` or `[time, value, ease]`: seconds on the part's
    clock, the value, and how it leaves for the next key (`linear` when
    none is written).
    """


ExprPlace: TypeAlias = Place | KeysPlace
"""
A property's value: a constant, or a function of the part's clock.

- ``Place``: A literal.

- ``KeysPlace``: `{ keys: [[time, value], …] }`.
"""


class Line(TypedDict, closed=True):
    """
    A line written in place: its points, each with its height.
    """
    line: list[tuple[float, float, float]]
    """
    `[lon, lat, height_m]`: WGS 84 degrees and metres above the
    ellipsoid, at least two points.
    """


When: TypeAlias = float | At
"""
An instant of the scene: seconds after `time.at`, or a date.

- ``float``: Scene seconds after `time.at`.

- ``At``: An RFC 3339 instant with its zone; `time.at` must then be one too.
"""


Stop: TypeAlias = tuple[Along, When]
"""
A stop: `[where, when]`.
"""


class TimedArgs(TypedDict, closed=True):
    """
    `timed`'s arguments.
    """
    of: Line
    """
    The line travelled.
    """
    stops: list[Stop]
    """
    `[where, when]`: where along the line the subject is at an instant
    of the scene. The places never go back and the instants strictly
    increase; two stops at one place are a dwell, the subject standing
    there while the world's clock goes on. Between two stops the
    subject moves at a constant speed along the line; before the first
    and after the last it stands at their place.
    """


class Timed(TypedDict, closed=True):
    """
    The `timed` operator: a line given times by the author's stops.
    """
    timed: TimedArgs


Track: TypeAlias = ExprPlace | Timed
"""
A place over time: a constant place, keys of places on the shown clock,
or a line timed by stops on the scene's clock.

- ``ExprPlace``: A place, or `{ keys: [[shown_s, place], …] }`.

- ``Timed``: `{ timed: { of: { line: … }, stops: … } }`.
"""


OffsetOf: TypeAlias = Subject | Track
"""
Where an offset starts.

- ``Subject``: The subject of the `follow` the offset is in.

- ``Track``: A place over time.
"""


class OffsetArgs(TypedDict, closed=True):
    """
    `offset`'s arguments: a point, and metres from it in one of two frames.
    `east_m` and `north_m` are along the local level at the point (east and
    true north); `ahead_m` and `right_m` are along the level too, turned to
    the camera's heading (`ahead_m` where the eye looks, `right_m` to its
    right). The two pairs are never mixed. `up_m` is along the vertical of
    the ellipsoid at the point, in both. Each number left out is 0; each is
    an expression of the shown clock.
    """
    of: OffsetOf
    """
    The point the offset starts from: `subject`, the subject of the
    `follow` it is in, or a place.
    """
    up_m: NotRequired[ExprNumber]
    east_m: NotRequired[ExprNumber]
    north_m: NotRequired[ExprNumber]
    ahead_m: NotRequired[ExprNumber]
    right_m: NotRequired[ExprNumber]


class Offset(TypedDict, closed=True):
    """
    The `offset` operator.
    """
    offset: OffsetArgs


Gaze: TypeAlias = Offset | Track
"""
A gaze: a place to look at, or an offset from one.

- ``Offset``: `{ offset: … }`.

- ``Track``: A place over time.
"""


class TurnArgs(TypedDict, closed=True):
    """
    `turn`'s arguments: where it starts from, when, and how much it turns —
    a rate, or a number of turns over a time. A turn is a plain number of
    degrees, never read the short way: one turn and a half is 540°.
    """
    from_deg: NotRequired[ExprAngle]
    """
    The heading the turn starts from. An angle, or an expression the
    heading follows until the turn starts and turns from where it then
    is: one movement, never a swing back to a stated bearing.
    """
    start_s: NotRequired[float]
    """
    Shown seconds at which the turn starts; 0 when left out.
    """
    rate_deg_s: NotRequired[float]
    """
    Degrees a second, clockwise positive, for as long as the camera
    lasts.
    """
    turns: NotRequired[float]
    """
    Whole turns or parts of one, clockwise positive, made at a constant
    rate over `over_s`; the heading then holds.
    """
    over_s: NotRequired[float]
    """
    The seconds `turns` take, more than zero.
    """


class Turn(TypedDict, closed=True):
    """
    The `turn` operator.
    """
    turn: TurnArgs


Heading: TypeAlias = ExprAngle | Turn
"""
A heading: an angle expression, or a turn.

- ``ExprAngle``: An angle, or `{ keys: … }` of angles, each read the short way.

- ``Turn``: `{ turn: … }`: a turn, which may go round more than once.
"""


class Follow(TypedDict, closed=True):
    """
    The eye behind a subject, at a distance, looking down at a pitch; the
    gaze on the subject, or on a place of its own.
    """
    subject: Track
    """
    What the camera follows.
    """
    heading_deg: Heading
    """
    The direction the eye looks along, degrees clockwise from north: the
    eye stands back from the subject against it.
    """
    pitch_deg: ExprNumber
    """
    How far above the subject the eye stands, as the angle below the
    horizon at which it sees the subject.
    """
    distance_m: ExprNumber
    """
    Metres from the eye to the subject, more than zero.
    """
    look_at: NotRequired[Gaze]
    """
    Where the eye looks; the subject when left out. The eye stays where
    the subject, heading, pitch and distance put it: only the line of
    sight changes.
    """


class Pose(TypedDict, closed=True):
    """
    An eye and where it looks, each an expression of the shown clock.
    """
    eye: Track
    """
    Where the eye is.
    """
    heading_deg: Heading
    """
    Degrees clockwise from true north, a full turn either way, or a
    `turn`.
    """
    pitch_deg: ExprNumber
    """
    Degrees of the line of sight below the horizon: 0 level, 90 straight
    down, negative up.
    """


class Camera(TypedDict, closed=True):
    """
    `camera`: in this version, one planned span — a pose or a follow — and
    the field of view.
    """
    pose: NotRequired[Pose]
    """
    The eye where the pose puts it, for the whole scene.
    """
    follow: NotRequired[Follow]
    """
    The eye behind a subject, for the whole scene.
    """
    field_deg: NotRequired[ExprNumber]
    """
    The picture's vertical field of view, degrees, more than 0 and less
    than 180, on the shown clock; the host's own when left out.
    """


Daylight: TypeAlias = Literal['daylight']
"""
The word `daylight`.
"""


ProviderAssetService = TypedDict(
    'ProviderAssetService',
    {
        'asset-service': AssetService,
    },
    closed=True,
)


class ProviderCatalogue(TypedDict, closed=True):
    catalogue: str


Scheme: TypeAlias = Literal['webmercator', 'geographic']
"""
A tiling scheme of an imagery template.

- ``Literal['webmercator']``: Web Mercator (EPSG:3857), one tile at level 0, row 0 in the north.

- ``Literal['geographic']``: Geographic (EPSG:4326), two tiles at level 0, row 0 in the north.
"""


class Tiles(TypedDict, closed=True):
    """
    Imagery from a URL template.
    """
    template: str
    """
    An `http` or `https` address naming `{z}`, `{x}` and `{y}`.
    """
    scheme: NotRequired[Scheme]
    """
    `webmercator` when left out.
    """
    levels: NotRequired[tuple[int, int]]
    """
    The first and last level the template serves, each from 0 to 30.
    Deeper than the last, its tiles are stretched.
    """


class ProviderTiles(TypedDict, closed=True):
    tiles: Tiles


class ProviderUrl(TypedDict, closed=True):
    url: str


Provider: TypeAlias = ProviderUrl | ProviderTiles | ProviderCatalogue | ProviderAssetService
"""
Where a source comes from: its provider, and that provider's own way of
naming the thing.

- ``ProviderUrl``: An address that speaks a protocol the engine knows: for the ground, a quantized-mesh terrain's `layer.json`.

- ``ProviderTiles``: Imagery from a URL template.

- ``ProviderCatalogue``: The id of an entry of the source catalogue the host loaded: lower case, `[a-z0-9._-]`.

- ``ProviderAssetService``: An asset of an asset service the host configured.
"""


Ground = TypedDict(
    'Ground',
    {
        'from': Provider,
        'credential': NotRequired[str],
        'attribution': NotRequired[str],
    },
    closed=True,
)
"""
`ground`: the relief everything stands on.
"""


LayerKind: TypeAlias = Literal['imagery', 'tileset']
"""
The kinds of layer this version reads.

- ``Literal['imagery']``: Pictures by tile, draped on the ground.

- ``Literal['tileset']``: OGC 3D Tiles content, drawn over the globe: where it has content it takes the ground's place, unless it says it stands on the ground ([`TilesetGround`]); elsewhere the globe shows.
"""


TilesetGround: TypeAlias = Literal['replaced', 'kept']
"""
What a tileset does to the ground under it: `ground:` of a `tileset`
layer.

- ``Literal['replaced']``: Its content is the surface where it has content — a mesh of the whole of it, the ground and what stands on it — and the ground under it, drawn where its tiles have not arrived, is refined coarser. The default.

- ``Literal['kept']``: Its content stands on the ground — trees, buildings — and the ground between them is refined as finely as anywhere else.
"""


Layer = TypedDict(
    'Layer',
    {
        'name': str,
        'kind': LayerKind,
        'from': Provider,
        'credential': NotRequired[str],
        'attribution': NotRequired[str],
        'visible': NotRequired[bool],
        'detail': NotRequired[float],
        'ground': NotRequired[TilesetGround],
    },
    closed=True,
)
"""
One layer of `layers`.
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


KeyWhen: TypeAlias = tuple[float, When] | tuple[float, When, Ease]
"""
One key: `[time, value]`, or `[time, value, ease]`.

- ``tuple[float, When]``: `[time, value]`: seconds on the part's clock, then the value, left linearly for the next key.

- ``tuple[float, When, Ease]``: `[time, value, ease]`: the value, left for the next key as the ease says.
"""


class KeysWhen(TypedDict, closed=True):
    """
    The `keys` operator: keys whose times strictly increase, at least one.
    """
    keys: list[KeyWhen]
    """
    `[time, value]` or `[time, value, ease]`: seconds on the part's
    clock, the value, and how it leaves for the next key (`linear` when
    none is written).
    """


Pace: TypeAlias = float | KeysWhen
"""
`time.pace`: how the scene's clock follows the shown one.

- ``float``: Scene seconds for each shown second, at least 0: 1 is real time, 60 an hour a minute, 0 the world held while the pictures go on.

- ``KeysWhen``: `{ keys: [[shown_s, when], …] }`: the scene's clock itself, the instant of the scene at each shown second — seconds after `time.at`, or a date. It starts at `time.at` (0 at the first picture) and never goes back; a flat stretch holds the world while the pictures go on. Every ease keeps it between its keys, so an eased clock never runs backwards either; after the last key the world holds.
"""


class Time(TypedDict, closed=True):
    """
    `time`: the scene's clock. This version reads its date, `at`, and its
    `pace`: a constant, or keys of the clock.
    """
    at: NotRequired[At]
    """
    The scene's date at the first picture; `now` by default.
    """
    pace: NotRequired[Pace]
    """
    How the scene's clock follows the shown one: scene seconds for each
    shown second (1, real time, by default), or the clock's keys.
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
    ground: NotRequired[Ground]
    layers: NotRequired[list[Layer]]
    """
    Everything drawn, in order. This version reads `imagery` layers.
    """
    camera: NotRequired[Camera]
    authoring: NotRequired[object]
    """
    The authoring tool's own value: anything it keeps to edit the scene
    again, never read by a player and outside the scene's digest.
    """
