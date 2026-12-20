// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// A run along tape time, assembled from the worker's windows (api.ts): the
// drawn frames with their tape and wall instants, the checker's anomalies per
// frame, the flight's segments and tracks at each frame's tape instant. Pure;
// no MCAP here.

import { DETECTORS, STRIP_DETECTORS, type AnomaliesWindow, type Detector, type FlightResponse, type Manifest, type Segment, type TimelineWindow } from './api.ts';

export type { Segment } from './api.ts';

/** The part of the manifest the timeline needs. */
export type ManifestPart = Pick<Manifest, 'validity'> & { render?: { wall_period_s?: number } };

/** The strips' order when the summary states none. */
export const DEFAULT_DETECTOR_ORDER = ['holes', 'download_delay', 'flicker', 'texture_change', 'vertex_change'];

export interface DetectorSeries {
  pixels: number[];
  fraction: number[];
  magnitude: (number | null)[];
  events: number[];
}

/** What the checker found, one entry per drawn frame in every array. A detector the session has no rows of is absent. */
export interface Checked {
  detectors: Partial<Record<Detector, DetectorSeries>>;
  /** `holes` fraction of the screen. */
  holes_fraction: number[];
  /** `download_delay` magnitude, s (a null magnitude, nothing waiting, is 0). */
  download_delay_s: number[];
  /** `download_delay` events: tiles waiting. */
  download_waiting: number[];
}

/** One run along tape time: every array has `frames` entries; index n is drawn frame n. */
export interface Timeline {
  valid: boolean;
  reasons: string[];
  pace: string | null;
  wall_period_s: number;
  frames: number;
  /** The step each frame was drawn on. */
  step: number[];
  tape_s: number[];
  wall_s: number[];
  frame_s: number[];
  detector_order: string[];
  /** Null when the session carries no anomalies: the run has not been checked. */
  checked: Checked | null;
  /** Absent when the session carries no flight. */
  segments?: Segment[];
  ground_speed_mps?: number[];
  agl_m?: number[];
}

const fail = (m: string): never => {
  throw new Error(`session.mcap: ${m}`);
};

/** The summary's `detector_order`, or the default. */
export function detectorOrder(summary: unknown): string[] {
  const order = (summary as { detector_order?: unknown } | null)?.detector_order;
  return Array.isArray(order) && order.length && order.every((d) => typeof d === 'string') ? order : DEFAULT_DETECTOR_ORDER;
}

/** Value of a per-tape-frame series at instant `t`, linear between the two tape frames around it, held at the ends. */
export function interpolate(ts: number[], vs: number[], t: number): number {
  if (t <= ts[0]) return vs[0];
  const last = ts.length - 1;
  if (t >= ts[last]) return vs[last];
  let lo = 0;
  let hi = last;
  while (hi - lo > 1) {
    const mid = (lo + hi) >> 1;
    if (ts[mid] <= t) lo = mid;
    else hi = mid;
  }
  const span = ts[hi] - ts[lo];
  return span > 0 ? vs[lo] + ((vs[hi] - vs[lo]) * (t - ts[lo])) / span : vs[lo];
}

/** The anomalies of a run of `frames` drawn frames from its windows' rows, or null when there are none. Throws when a strip's detector misses a frame. */
export function assembleAnomalies(windows: AnomaliesWindow[], frames: number): Checked | null {
  if (!windows.some((w) => Object.keys(w.rows).length)) return null;
  const detectors: Partial<Record<Detector, DetectorSeries>> = {};
  for (const w of windows) {
    for (const d of DETECTORS) {
      const rows = w.rows[d];
      if (!rows) continue;
      const s = (detectors[d] ??= {
        pixels: new Array<number>(frames).fill(Number.NaN),
        fraction: new Array<number>(frames).fill(Number.NaN),
        magnitude: new Array<number | null>(frames).fill(null),
        events: new Array<number>(frames).fill(Number.NaN),
      });
      rows.frame.forEach((n, i) => {
        if (n >= frames) fail(`/anomalies has a row for frame ${n}, but the run drew ${frames} frames`);
        if (!Number.isNaN(s.pixels[n])) fail(`/anomalies has ${d} twice for frame ${n}`);
        s.pixels[n] = rows.pixels[i];
        s.fraction[n] = rows.fraction[i];
        s.magnitude[n] = rows.magnitude[i];
        s.events[n] = rows.events[i];
      });
    }
  }
  for (const d of STRIP_DETECTORS) if (!detectors[d]) fail(`/anomalies has no ${d} rows: every drawn frame has one row per detector`);
  for (const d of DETECTORS) {
    const missing = detectors[d]?.pixels.findIndex((x) => Number.isNaN(x)) ?? -1;
    if (missing >= 0) fail(`/anomalies has no ${d} row for frame ${missing}: every drawn frame has one row per detector`);
  }
  const holes = detectors.holes as DetectorSeries;
  const delay = detectors.download_delay as DetectorSeries;
  return { detectors, holes_fraction: holes.fraction, download_delay_s: delay.magnitude.map((m) => m ?? 0), download_waiting: delay.events };
}

/**
 * The timeline from the worker's windows, in window order: frames 0 to N-1
 * with none missing; wall instants from the first drawn frame; a frame lasts
 * until the next one, the last one the manifest's `render.wall_period_s`;
 * the strips in the summary's order; the flight's tracks interpolated at each
 * frame's tape instant.
 */
export function assembleTimeline(manifest: ManifestPart, summary: unknown, windows: TimelineWindow[], anomalies: AnomaliesWindow[] | null, flight: FlightResponse): Timeline {
  const frame = windows.flatMap((w) => w.frame);
  if (!frame.length) fail('/viewer/pace has no message: the run drew no frame');
  frame.forEach((f, n) => {
    if (f !== n) fail(`/viewer/pace has no frame ${n}${f < n ? ` (frame ${f} twice)` : ''}`);
  });
  const step = windows.flatMap((w) => w.step);
  const tape_s = windows.flatMap((w) => w.tape_s);
  const wall = windows.flatMap((w) => w.wall);
  const paces = new Set(windows.flatMap((w) => w.pace));
  if (paces.size !== 1) fail(`/viewer/pace mixes paces: ${[...paces].join(', ')}`);
  const period = manifest.render?.wall_period_s;
  if (typeof period !== 'number' || !(period > 0)) return fail('the manifest has no render.wall_period_s: the last frame has no duration');
  const wall_s = wall.map((w) => w - wall[0]);
  const frame_s = wall_s.map((w, i) => (i + 1 < wall_s.length ? wall_s[i + 1] - w : period));
  const along = flight && {
    segments: flight.segments,
    ground_speed_mps: tape_s.map((t) => interpolate(flight.tape_s, flight.ground_speed_mps, t)),
    agl_m: tape_s.map((t) => interpolate(flight.tape_s, flight.agl_m, t)),
  };
  return validateTimeline({
    valid: manifest.validity?.valid === true,
    reasons: manifest.validity?.reasons ?? [],
    pace: [...paces][0] ?? null,
    wall_period_s: period,
    frames: frame.length,
    step,
    tape_s,
    wall_s,
    frame_s,
    detector_order: detectorOrder(summary),
    checked: anomalies ? assembleAnomalies(anomalies, frame.length) : null,
    ...(along ?? {}),
  });
}

/** Check the segments: ordered, each with a kind (any name: the composer grows kinds) and start <= end. Throws a readable error. */
export function validateSegments(segments: unknown): Segment[] {
  if (!Array.isArray(segments)) throw new Error('timeline: segments must be an array');
  let last = -Infinity;
  for (const s of segments as Partial<Segment>[]) {
    if (!s || typeof s.kind !== 'string' || s.kind === '') throw new Error('timeline: a segment needs a kind');
    const { start_s: a, end_s: b } = s;
    if (!(typeof a === 'number' && typeof b === 'number' && Number.isFinite(a) && Number.isFinite(b) && a <= b)) throw new Error('timeline: a segment needs start_s <= end_s');
    if (a < last - 1e-9) throw new Error('timeline: segments must be in order');
    last = b;
  }
  return segments as Segment[];
}

/** Check a timeline (lengths, order, detectors, segments); throws a readable error. Returns it. */
export function validateTimeline(t: unknown): Timeline {
  const bad = (m: string): never => {
    throw new Error(`timeline: ${m}`);
  };
  if (typeof t !== 'object' || t === null) return bad('not an object');
  const tl = t as Timeline;
  if (typeof tl.valid !== 'boolean' || !Array.isArray(tl.reasons)) bad('valid and reasons are required');
  if (!Array.isArray(tl.detector_order) || !tl.detector_order.length) bad('detector_order is required');
  if (!Number.isInteger(tl.frames) || tl.frames < 1) bad('frames must be a positive integer');
  const series = (k: string, v: unknown) => {
    if (!Array.isArray(v) || v.length !== tl.frames) bad(`${k} must have ${tl.frames} entries`);
  };
  for (const k of ['step', 'tape_s', 'wall_s', 'frame_s'] as const) series(k, tl[k]);
  for (let i = 1; i < tl.frames; i += 1) if (!(tl.tape_s[i] >= tl.tape_s[i - 1])) bad('tape_s must not decrease');
  if (tl.checked === undefined) bad('checked is required (null when the run has not been checked)');
  if (tl.checked !== null) {
    const c = tl.checked;
    for (const k of ['holes_fraction', 'download_delay_s', 'download_waiting'] as const) series(k, c[k]);
    for (const d of DETECTORS) {
      const s = c.detectors?.[d];
      if (s) for (const col of ['pixels', 'fraction', 'magnitude', 'events'] as const) series(`${d}.${col}`, s[col]);
    }
    for (const d of STRIP_DETECTORS) if (!c.detectors?.[d]) bad(`detector ${d} is missing`);
  }
  if (tl.segments !== undefined) validateSegments(tl.segments);
  for (const k of ['ground_speed_mps', 'agl_m'] as const) if (tl[k] !== undefined) series(k, tl[k]);
  return tl;
}
