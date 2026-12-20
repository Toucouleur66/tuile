# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) lapoule.dev
"""The scene document from Python.

Builders that write the document the model reads, and the model itself --
the Rust crate ``tuile-scene``, as a native extension -- to validate it,
write its canonical form and digest it. Nothing here re-implements a rule:
a document this package accepts is one the Rust model accepts, and its
digest is the one the Rust model computes.

The types (``tuile_scene.types``) are generated from the JSON Schema the
model emits; they describe what the builders take and return. Expressions
beyond a constant and ``keys`` -- the rest of the algebra, and a Python
function traced into an expression (the design's "traced road") -- are not
in this version; the generated ``Expr...`` aliases are their place.
"""

from __future__ import annotations

import json
from datetime import datetime, timezone
from typing import (
    TYPE_CHECKING,
    Any,
    Dict,
    Mapping,
    NamedTuple,
    Optional,
    Sequence,
    Tuple,
    Union,
    cast,
    overload,
)

from . import _native
# The generated types are for type checkers: at run time the document is
# plain dicts and lists, and nothing imports typing-extensions.
if TYPE_CHECKING:
    from .types import (
        Atmosphere,
        Direction,
        Document,
        Interface,
        KeysNumber,
        KeysTriple,
        Look,
        Medium,
        Module,
        ParamType,
        Physical,
        Planet,
        Sky,
        Time,
    )

__all__ = [
    "AIR_SCHEMA",
    "LANGUAGE_VERSION",
    "Checked",
    "SceneRefusal",
    "at",
    "check",
    "direction",
    "from_json",
    "from_yaml",
    "keys",
    "module",
    "physical",
    "scene",
    "schema",
]

#: The ``scene`` number of the documents this package writes and reads.
LANGUAGE_VERSION = 0

#: The schema an atmosphere's ``physical`` block is written against.
AIR_SCHEMA = "tuile-air-defaults/1"

if _native.language_version() != LANGUAGE_VERSION:
    raise ImportError(
        f"the model reads scene {_native.language_version()}, "
        f"this package writes scene {LANGUAGE_VERSION}"
    )


class SceneRefusal(ValueError):
    """A document the model refuses: the node, the refusal's name, its sentence."""

    def __init__(self, message: str, path: str, code: str) -> None:
        super().__init__(message)
        #: The node refused, as a JSON Pointer ("" for the whole document).
        self.path = path
        #: The refusal's name: ``out-of-range``, ``unknown-field``...
        self.code = code


class Checked(NamedTuple):
    """A document as the model reads it, its canonical form, digest and YAML."""

    document: Dict[str, Any]
    canonical: str
    digest: str
    yaml: str


def _run(text: str, notation: str) -> Checked:
    try:
        out = _native.check(text, notation)
    except _native.SceneRefusal as error:
        message, path, code = error.args
        raise SceneRefusal(message, path, code) from None
    return Checked(
        document=json.loads(out["canonical"]),
        canonical=out["canonical"],
        digest=out["digest"],
        yaml=out["yaml"],
    )


def check(document: Document) -> Checked:
    """Validates a document given as a dict, or raises ``SceneRefusal``."""
    # `allow_nan=False`: an infinity is refused here as JSON cannot write it.
    return _run(json.dumps(document, allow_nan=False), "json")


def from_json(text: str) -> Checked:
    """``check`` for a document written in JSON."""
    return _run(text, "json")


def from_yaml(text: str) -> Checked:
    """``check`` for a document written in the strict YAML profile."""
    return _run(text, "yaml")


def schema() -> Dict[str, Any]:
    """The JSON Schema the model emits, parsed."""
    return json.loads(_native.schema())


# Builders. Each returns plain data, the document's own words; the parts left
# out are left out of the document, so the model's defaults fill them.


def _defined(parts: Mapping[str, Any]) -> Dict[str, Any]:
    return {key: value for key, value in parts.items() if value is not None}


def scene(
    *,
    time: Optional[Time] = None,
    sky: Optional[Sky] = None,
    atmosphere: Optional[Atmosphere] = None,
    look: Optional[Look] = None,
) -> Document:
    """A whole document: ``scene`` set, the parts given, nothing else."""
    out: Dict[str, Any] = {"scene": LANGUAGE_VERSION}
    out.update(_defined({"time": time, "sky": sky, "atmosphere": atmosphere, "look": look}))
    return cast("Document", out)


@overload
def keys(*pairs: Tuple[float, float]) -> KeysNumber: ...
@overload
def keys(*pairs: Tuple[float, Sequence[float]]) -> KeysTriple: ...
def keys(*pairs: Tuple[float, Any]) -> Any:
    """A value keyed in time: ``keys((0, 0.4), (3600, 0.85))``."""
    return {"keys": [[time, value] for time, value in pairs]}


def at(when: Union[str, datetime]) -> str:
    """``time.at``: ``"now"``, an RFC 3339 text as written, or an aware datetime (in UTC)."""
    if isinstance(when, datetime):
        if when.tzinfo is None:
            raise ValueError("a datetime without a time zone names no instant")
        text = when.astimezone(timezone.utc).isoformat()
        return text.replace("+00:00", "Z")
    return when


def direction(azimuth_deg: Any, elevation_deg: Any) -> Direction:
    """A direction in the sky: azimuth clockwise from true north, elevation."""
    return cast("Direction", {"azimuth_deg": azimuth_deg, "elevation_deg": elevation_deg})


def physical(*, medium: Optional[Medium] = None, planet: Optional[Planet] = None) -> Physical:
    """An atmosphere's ``physical`` block, its schema written in."""
    out = {"schema": AIR_SCHEMA, **_defined({"medium": medium, "planet": planet})}
    return cast("Physical", out)


def module(
    *,
    url: str,
    digest: str,
    implements: Interface,
    params: Optional[Mapping[str, ParamType]] = None,
) -> Module:
    """A module brought by the author: where, its digest, what it implements."""
    out = _defined(
        {"from": {"url": url}, "digest": digest, "implements": implements, "params": params}
    )
    return cast("Module", out)
