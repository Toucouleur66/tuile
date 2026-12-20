# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) lapoule.dev
"""The extension module's signatures (the crate tuile-scene-python)."""

from typing import TypedDict

class _Checked(TypedDict):
    canonical: str
    digest: str
    yaml: str

class SceneRefusal(Exception):
    """``args`` is (message, path, code)."""

def check(text: str, notation: str) -> _Checked: ...
def schema() -> str: ...
def language_version() -> int: ...
