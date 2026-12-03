#!/usr/bin/env python3
# SPDX-License-Identifier: MIT OR Apache-2.0
# Copyright (c) lapoule.dev
"""The Moon's surface table, `crates/tuile-atmosphere/src/moon.surface`,
rebuilt from the public archive: its albedo and its relief on one global
grid of 4 pixels a degree.

    python3 -I scripts/moon-surface.py tile <WAC tile .IMG> <partial dir>
    python3 -I scripts/moon-surface.py build <data dir> <partial dir> <out>

`tile` reduces one 566 nm tile of the LROC WAC Hapke-normalised mosaic
(76 px/deg, 70°S to 70°N) to the cells of the 4 px/deg grid it covers and
writes their sums, so that a 146 MB tile can be deleted before the next is
fetched. `build` reads the eight partials, the LOLA albedo map LDAM_4 (for
the poles beyond 70°) and the LOLA shape map LDEM_4, and writes the table.

Every input is named by its product id and checked against the size its
label states and the SHA-256 below before a byte of it is read as data.
The output is the same bytes on any machine: each cell's sum is taken in
integers (every float32 value scaled by 2^37, exact for the range the data
spans), and every float that reaches the output is formed by IEEE
operations in one fixed order.

The grid is LDEM_4's: 1440 × 720 cells, pixel-registered, the first row
the northernmost (cell centres at 89.875°N … 89.875°S), the first column
at 0.125°E, longitudes east, in the Moon's mean-Earth/polar-axis frame.

The table, little-endian, rows north to south, coded so that a transport's
compression (gzip, brotli) finds what repeats:

- `MOONSRF2` (8 bytes), width and height (u32);
- the albedo's 256 levels (u16 each, I/F × 65 536): a geometric ladder in
  integers, from the darkest cell up, each level the one before plus its
  share `ALBEDO_GROWTH` / 10 000 rounded up — the least growth whose top
  level reaches the brightest cell. A cell is the nearest level: within
  half a step, under half a percent of its I/F;
- the albedo, one byte a cell, its level's index, each row coded as the
  difference to the cell before (wrapping, the first cell from 0);
- the heights, in steps of `HEIGHT_STEP_M` metres above a sphere of
  1 737.4 km (i16 a cell), each row coded the same way, all the low bytes
  first and then all the high bytes.

Every step is integer arithmetic: the same bytes on any machine.

Sources (credited in NOTICE):
- LROC WAC Hapke-normalised 566 nm mosaic, LROLRC_2001/DATA/MDR/WAC_HAPKE
  (Sato et al. 2014, JGR Planets 119, 1775; Sato et al. 2017, Icarus 296,
  216): I/F normalised to incidence = phase = 60°, emission = 0°.
- LOLA GDR LDAM_4 (Lemelin et al. 2016): normal albedo at 1064 nm.
- LOLA GDR LDEM_4: radius minus 1 737.4 km, 0.5 m a unit.
"""
import hashlib
import math
import re
import struct
import sys
from pathlib import Path
from typing import Any, Callable, TypeVar, overload

import numpy as np

T = TypeVar("T")

PPD = 4
WIDTH, HEIGHT = 360 * PPD, 180 * PPD
WAC_PPD = 76
SCALE = 2**37  # float32 → integer, exact for 2^-14 <= v < 2^26
ALBEDO_CODE = 2**16  # u16 code = round(I/F × 65 536)
# The heights' step: LDEM_4's half metres four at a time. Under the half
# float a shader reads them in above 3.4 km (3.3 m), and the slopes it
# leaves are off by at most 1.3e-4 rad (a cell either side, 15.2 km).
HEIGHT_STEP_DN = 4
HEIGHT_STEP_M = 2
# Beyond the mosaic's 70°, the LOLA albedo scaled onto it by a least-squares
# line fitted over the cells both cover from 60° to 70°, north and south.
FIT_FROM_DEG = 60
# From 60° to 70° the sun of the mosaic's images stood low, and some crater
# floors lay in shadow in all of them: their median I/F is the shadow's, not
# the ground's. The laser's albedo (lit by the instrument, at zero phase)
# has no shadow, so a cell there darker than its scaled LOLA albedo by more
# than SHADOW_SIGMAS times the fit's rms takes that albedo instead.
SHADOW_SIGMAS = 5

WAC_TILES = {
    # product id: (bytes, SHA-256). The northern tiles hold one line more
    # than 70° (5 321 against 5 320), as their labels state.
    "WAC_HAPKE_566NM_E350N0450": (145_609_920,
        "84517fb17f897edfa2c587ad5eccbf9cd2a5181882ae244a2aae2c23aac225bd"),
    "WAC_HAPKE_566NM_E350S0450": (145_582_560,
        "524dec9b183d10b7a7c78965bab3194baf12e7372f79fb4cbecb182dccd518ee"),
    "WAC_HAPKE_566NM_E350N1350": (145_609_920,
        "751cd015f0724641c68b9cc630b53dad33d9226841471423440e97f8e13f1b59"),
    "WAC_HAPKE_566NM_E350S1350": (145_582_560,
        "e63b91e7d7575a59a928b64de9da9b7d6aab21a0bffb483e84d97611975967c5"),
    "WAC_HAPKE_566NM_E350N2250": (145_609_920,
        "b8b1cf48e37b56c352e90866593d58428a0f1fe5fc8add981ab4e80f073dc28f"),
    "WAC_HAPKE_566NM_E350S2250": (145_582_560,
        "5dc018cd3e59a55584910780e6a9a81ce83b163b38f99656cfa361c875a4cdda"),
    "WAC_HAPKE_566NM_E350N3150": (145_609_920,
        "4a676801e8ee8c6ab8ba96e6c3e286db29ea6988b7bcfa16e7a903522db1b60a"),
    "WAC_HAPKE_566NM_E350S3150": (145_582_560,
        "0aabaf2dfa0d84b2d73330b4e073fc8145294bc4cfe41b2faa6c20c676782d97"),
}
LOLA = {
    "ldem_4.img": (2_073_600, "c04632eba6449af49e3108ed7c25b3b1c450600abd3690df4fc815853a1af476"),
    "ldem_4.lbl": (5_107, "b5a197b4d417e3b5e0e84f8fe15f9a1d2203b8eb5d7213236c0ffbc86e940cc6"),
    "ldam_4.jp2": (1_135_991, "8ea9c27d224a7643b8b258fa0b58317dc8623c0d8890a491b3a3be5e0fa8c159"),
    "ldam_4_jp2.lbl": (5_597, "e167dd53a8968ea9a84b1f9b02fc946cd80870200f09543dd5e8c241f365c9c3"),
}


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def checked(path, size, digest):
    """`path`, once its size and SHA-256 are what they should be."""
    got = path.stat().st_size
    if got != size:
        sys.exit(f"{path}: {got} bytes, {size} expected")
    if digest is not None and sha256(path) != digest:
        sys.exit(f"{path}: SHA-256 is not {digest}")
    return path


@overload
def keyword(text: str, name: str) -> str: ...
@overload
def keyword(text: str, name: str, kind: Callable[[str], T]) -> T: ...
def keyword(text: str, name: str, kind: Callable[[str], Any] = str) -> Any:
    """A PDS3 label's value of `name`, read by `kind`."""
    m = re.search(rf"^\s*{name}\s*=\s*\"?([^\"\s<]+)", text, re.M)
    if m is None:
        sys.exit(f"label without {name}")
    return kind(m.group(1))


def tile(src, out_dir):
    src = Path(src)
    product = src.stem
    if product not in WAC_TILES:
        sys.exit(f"{product}: not one of the eight 566 nm tiles")
    size, digest = WAC_TILES[product]
    with open(src, "rb") as f:
        label = f.read(32768).decode("latin-1")
    end = re.search(r"^END\s*$", label, re.M)
    if end is None:
        sys.exit(f"{product}: no label end in the first 32 KiB")
    label = label[: end.end()]
    record = keyword(label, "RECORD_BYTES", int)
    records = keyword(label, "FILE_RECORDS", int)
    if record * records != size:
        sys.exit(f"{product}: label says {record * records} bytes, {size} expected")
    checked(src, size, digest)
    got = sha256(src)
    if keyword(label, "PRODUCT_ID") != product:
        sys.exit(f"{product}: label names another product")
    start = (keyword(label, "\\^IMAGE", int) - 1) * record
    lines = keyword(label, "LINES", int)
    samples = keyword(label, "LINE_SAMPLES", int)
    if keyword(label, "SAMPLE_TYPE") != "PC_REAL" or keyword(label, "SAMPLE_BITS", int) != 32:
        sys.exit(f"{product}: not little-endian float32")
    if start + lines * samples * 4 > size:
        sys.exit(f"{product}: the image runs past the file")
    res = keyword(label, "MAP_RESOLUTION", float)
    if abs(res - WAC_PPD) > 1e-6:
        sys.exit(f"{product}: {res} px/deg")
    if keyword(label, "CENTER_LATITUDE", float) != 0 or keyword(label, "CENTER_LONGITUDE", float) != 0:
        sys.exit(f"{product}: projection not centred at 0°, 0°")
    # Centre of line m (0-based) at latitude (L - m)/76, of sample k at
    # longitude (k - S)/76: both offsets are half-integers.
    line_offset = keyword(label, "LINE_PROJECTION_OFFSET", float)
    sample_offset = keyword(label, "SAMPLE_PROJECTION_OFFSET", float)
    l2, s2 = round(2 * line_offset), round(2 * sample_offset)
    if abs(2 * line_offset - l2) > 1e-6 or abs(2 * sample_offset - s2) > 1e-6 or l2 % 2 == 0 or s2 % 2 == 0:
        sys.exit(f"{product}: offsets {line_offset}, {sample_offset} not pixel-registered")
    k = WAC_PPD // PPD  # 19 pixels a cell side
    # Cell of a centre: floor(2 × (L - m) / (2 × 19)) for latitude, counted
    # up from the equator; floor(2 × (k - S) / 38) for longitude.
    m = np.arange(lines)
    lat_cell = np.floor_divide(l2 - 2 * m, 2 * k)
    s = np.arange(samples)
    lon_cell = np.floor_divide(2 * s - s2, 2 * k)
    if lon_cell.min() < 0 or lon_cell.max() >= WIDTH:
        sys.exit(f"{product}: longitudes outside 0°–360°")
    image = np.memmap(src, dtype="<f4", mode="r", offset=start, shape=(lines, samples))
    sums = np.zeros((HEIGHT, WIDTH), dtype=np.int64)
    counts = np.zeros((HEIGHT, WIDTH), dtype=np.int64)
    limit = 70 * PPD
    skipped = 0
    for row in range(lines):
        c = int(lat_cell[row])
        if c >= limit or c < -limit:
            skipped += 1
            continue
        v = np.asarray(image[row], dtype=np.float64)
        # The ISIS special values are float32s about -3.4e38; no I/F is <= 0.
        good = np.isfinite(v) & (v > 0)
        q = np.where(good, np.rint(v * SCALE), 0).astype(np.int64)
        r = HEIGHT // 2 - 1 - c
        np.add.at(sums[r], lon_cell, q)
        np.add.at(counts[r], lon_cell, good.astype(np.int64))
    out = Path(out_dir) / f"{product}.npz"
    np.savez(out, sums=sums, counts=counts, product=product, sha256=got)
    filled = counts > 0
    print(f"{product} sha256 {got}: {int(filled.sum())} cells, "
          f"{int(counts.sum())} pixels, {int(lines * samples - counts.sum())} without data "
          f"({skipped} lines beyond 70°)")


def ldem(data):
    path = checked(data / "ldem_4.img", *LOLA["ldem_4.img"])
    label = checked(data / "ldem_4.lbl", *LOLA["ldem_4.lbl"]).read_text("latin-1")
    assert keyword(label, "LINES", int) == HEIGHT and keyword(label, "LINE_SAMPLES", int) == WIDTH
    assert keyword(label, "SAMPLE_TYPE") == "LSB_INTEGER" and keyword(label, "SAMPLE_BITS", int) == 16
    assert keyword(label, "SCALING_FACTOR", float) == 0.5 and keyword(label, "CENTER_LONGITUDE", float) == 180
    h = np.fromfile(path, dtype="<i2").reshape(HEIGHT, WIDTH)
    # The label's extremes, to one unit: it states a minimum of -17 758 that
    # the file holds as -17 757 (its maximum, 21 008, exactly).
    assert abs(int(h.min()) - keyword(label, "MINIMUM", int)) <= 1
    assert abs(int(h.max()) - keyword(label, "MAXIMUM", int)) <= 1
    return h


def ldam(data):
    from PIL import Image

    path = checked(data / "ldam_4.jp2", *LOLA["ldam_4.jp2"])
    label = checked(data / "ldam_4_jp2.lbl", *LOLA["ldam_4_jp2.lbl"]).read_text("latin-1")
    assert keyword(label, "WESTERNMOST_LONGITUDE", float) == -180
    assert keyword(label, "SCALING_FACTOR", float) == 0.0001  # of the JPEG 2000 integers
    raw = np.asarray(Image.open(path)).astype(np.int64)
    # A signed 16-bit JPEG 2000 image: the decoder hands it over offset by
    # 2^15. Checked against the label's extremes of the float product.
    a = (raw - 2**15) * 0.0001
    lo = keyword(label, "MINIMUM", float)
    hi = keyword(label, "MAXIMUM", float)
    assert raw.shape == (HEIGHT, WIDTH) and abs(a.min() - lo) < 1e-4 and abs(a.max() - hi) < 1e-4, (a.min(), a.max())
    # Columns from -180° to 0°–360°, as LDEM_4.
    return np.roll(a, -WIDTH // 2, axis=1)


ALBEDO_GROWTH = [0]


def albedo_ladder(darkest, brightest):
    """256 levels from `darkest`, each the one before plus its share
    g / 10 000 rounded up, `g` the least that reaches `brightest`."""
    for g in range(1, 10_000):
        ladder = [darkest]
        for _ in range(255):
            ladder.append(ladder[-1] + -(-ladder[-1] * g // 10_000))
        if ladder[-1] >= brightest:
            ALBEDO_GROWTH[0] = g
            return ladder
    sys.exit("no ladder reaches the brightest cell")


def row_deltas(x):
    """Each row as differences to the cell before, the first to nought —
    wrapped to the width it is stored in by the caller's cast."""
    return np.diff(x, axis=1, prepend=0) % 65536


def build(data, partial_dir, out):
    data, partial_dir = Path(data), Path(partial_dir)
    sums = np.zeros((HEIGHT, WIDTH), dtype=np.int64)
    counts = np.zeros((HEIGHT, WIDTH), dtype=np.int64)
    for product, (_, digest) in WAC_TILES.items():
        p = np.load(partial_dir / f"{product}.npz")
        if digest is None or str(p["sha256"]) != digest or str(p["product"]) != product:
            sys.exit(f"{product}: partial not made from the tile of SHA-256 {digest}")
        sums += p["sums"]
        counts += p["counts"]
    wac = np.full((HEIGHT, WIDTH), np.nan)
    have = counts > 0
    wac[have] = sums[have] / counts[have] / SCALE
    band = 70 * PPD
    north, south = HEIGHT // 2 - band, HEIGHT // 2 + band  # rows of 70°N, 70°S
    inside = np.zeros(HEIGHT, dtype=bool)
    inside[north:south] = True
    holes = int((~have[inside]).sum())
    lola = ldam(data)
    # The fit: cells from 60° to 70° on both sides that the mosaic covers.
    rows = np.r_[north : north + (70 - FIT_FROM_DEG) * PPD, south - (70 - FIT_FROM_DEG) * PPD : south]
    x = lola[rows][have[rows]]
    y = wac[rows][have[rows]]
    n = len(x)
    sx, sy = math.fsum(x), math.fsum(y)
    sxx, sxy = math.fsum(x * x), math.fsum(x * y)
    slope = (n * sxy - sx * sy) / (n * sxx - sx * sx)
    offset = (sy - slope * sx) / n
    resid = y - (slope * x + offset)
    rms = math.sqrt(math.fsum(resid * resid) / n)
    scaled = slope * lola + offset
    high = np.zeros(HEIGHT, dtype=bool)
    high[rows] = True
    shadowed = high[:, None] & have & (wac < scaled - SHADOW_SIGMAS * rms)
    albedo = np.where(inside[:, None] & have & ~shadowed, wac, scaled)
    # Holes inside the mosaic, if any, take the scaled LOLA albedo too.
    albedo = np.where(np.isnan(albedo), scaled, albedo)
    code = np.clip(np.rint(albedo * ALBEDO_CODE), 1, 65535).astype(np.int64)
    ladder = albedo_ladder(int(code.min()), int(code.max()))
    levels = np.array(ladder, dtype=np.int64)
    # The nearest level, the lower one on a tie.
    above = np.clip(np.searchsorted(levels, code), 1, 255)
    lower = levels[above - 1]
    upper = levels[above]
    index = np.where(code - lower <= upper - code, above - 1, above)
    h = ldem(data).astype(np.int64)
    steps = np.floor_divide(h + HEIGHT_STEP_DN // 2, HEIGHT_STEP_DN)
    with open(out, "wb") as f:
        f.write(b"MOONSRF2")
        f.write(struct.pack("<II", WIDTH, HEIGHT))
        f.write(levels.astype("<u2").tobytes())
        f.write(row_deltas(index).astype(np.uint8).tobytes())
        d = row_deltas(steps).astype("<u2")
        f.write((d & 0xFF).astype(np.uint8).tobytes())
        f.write((d >> 8).astype(np.uint8).tobytes())
    worst = float(np.max(np.abs(levels[index] / code - 1)))
    print(f"albedo ladder {ladder[0]} … {ladder[-1]} (growth {ALBEDO_GROWTH[0]}/10000), "
          f"worst cell {100 * worst:.3f} % of its I/F")
    print(f"{out}: {Path(out).stat().st_size} bytes, sha256 {sha256(out)}")
    print(f"mosaic holes inside 70°: {holes}; LOLA fit over {n} cells: "
          f"I/F = {slope:.6f} × LDAM + {offset:.6f}, rms {rms:.6f} "
          f"(mean I/F {sy / n:.6f}); {int(shadowed.sum())} shadowed cells take it")
    print(f"albedo {albedo.min():.5f} … {albedo.max():.5f}; "
          f"heights {steps.min() * HEIGHT_STEP_M} … {steps.max() * HEIGHT_STEP_M} m")


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "tile":
        tile(sys.argv[2], sys.argv[3])
    elif len(sys.argv) == 5 and sys.argv[1] == "build":
        build(sys.argv[2], sys.argv[3], sys.argv[4])
    else:
        sys.exit(__doc__)
