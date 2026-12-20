// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// The worker's read-only API, as the page and the worker both see it: routes,
// request and response types, and the binary framing of the pictures. Pure:
// nothing here reads MCAP (the worker does, worker/src/mcap/); the page's
// bundle imports this file and never the MCAP library.
//
//   GET /api/v1/scenarios                           ScenariosResponse
//   GET /api/v1/runs?scenario=<s>&digest=<d>        RunsResponse: finished runs only
//   GET /api/v1/run/<s>/<d>/<version>/<run>         RunResponse
//   GET /api/v1/run/<…>/timeline/<w>                TimelineWindow: drawn frames of step window w
//   GET /api/v1/run/<…>/anomalies/<w>               AnomaliesWindow: /anomalies rows of step window w
//   GET /api/v1/run/<…>/flight                      FlightResponse
//   GET /api/v1/run/<…>/video/<n>[?after=<p>]       VIDEO_TYPE: the access units from the key frame
//                                                   at or before drawn frame n (or from p + 1) to n
//
// Errors are `{ "error": "<readable message>" }` with a 4xx status. A run's
// responses never change once it is finished: they are cached as immutable.

export const API_ROOT = '/api/v1';

/** Steps (1/60 s each) in one timeline or anomalies window: 60 s of the run. */
export const WINDOW_STEPS = 3600;

/** The part of the manifest the page reads (docs/23-flight-bench.md, section 3.3). */
export interface Manifest {
  scenario: { name: string; digest: string };
  engine?: { version?: string };
  run?: { id?: string };
  host: { gpu?: string; driver?: string };
  render: { viewport: [number, number]; wall_period_s?: number };
  capture?: { codec?: string; gop?: number; b_frames?: number };
  validity?: { valid?: boolean; reasons?: string[]; unevaluated?: string[] };
}

export interface ScenariosResponse {
  /** Scenario name → its digests. */
  scenarios: Record<string, string[]>;
}

export interface RunEntry {
  id: string;
  manifest: Manifest;
  /** The summary record, or null when the checker wrote none. */
  summary: unknown;
}

export interface RunsResponse {
  /** Engine version → its finished runs, sorted by id (by start). */
  versions: Record<string, RunEntry[]>;
}

export interface RunResponse extends RunEntry {
  key: string;
  /** Timeline (and anomalies) windows of WINDOW_STEPS steps: 0 to windows - 1. */
  windows: number;
  /** Whether the session carries `/anomalies` (the run has been checked). */
  checked: boolean;
  /** Whether it carries `/flight/segments` and `/flight/frame`. */
  flight: boolean;
  /** Whether it carries `/video`. */
  video: boolean;
}

/** The drawn frames whose step falls in window w, in frame order; columns of equal length. */
export interface TimelineWindow {
  window: number;
  frame: number[];
  step: number[];
  tape_s: number[];
  /** The wall instant (Unix s) of the frame's step, from `/viewer/frame`. */
  wall: number[];
  pace: (string | null)[];
}

export interface DetectorRows {
  frame: number[];
  pixels: number[];
  fraction: number[];
  magnitude: (number | null)[];
  events: number[];
}

/** The detectors whose `/anomalies` rows the worker passes on. */
export const DETECTORS = ['hole_missing', 'hole_coarse', 'hole_texture_late', 'holes', 'flicker', 'texture_change', 'vertex_change', 'download_delay'] as const;
export type Detector = (typeof DETECTORS)[number];

/** The detectors the strips are drawn from: every drawn frame must have a row of each. */
export const STRIP_DETECTORS = ['holes', 'download_delay', 'flicker', 'texture_change', 'vertex_change'] as const;

/** The `/anomalies` rows of window w, by detector, as columns. */
export interface AnomaliesWindow {
  window: number;
  rows: Partial<Record<Detector, DetectorRows>>;
}

export interface Segment {
  kind: string;
  start_s: number;
  end_s: number;
}

/** The flight as composed, per tape frame, or null when the session carries none. */
export type FlightResponse = {
  segments: Segment[];
  tape_s: number[];
  ground_speed_mps: number[];
  agl_m: number[];
} | null;

// ---- pictures ---------------------------------------------------------------

/** The media type of a video response. */
export const VIDEO_TYPE = 'application/vnd.tuile.bench.video.v1';
/** Response headers of a video response. */
export const VIDEO_HEADERS = {
  /** The codec string (`avc1.PPCCLL`) of the group's key frame. */
  codec: 'x-bench-codec',
  /** "1" when the units start at a key frame (the decoder is reset), "0" when they continue from `after`. */
  reset: 'x-bench-reset',
} as const;

/** One H.264 access unit (Annex B) of drawn frame `frame`. */
export interface AccessUnit {
  frame: number;
  key: boolean;
  data: Uint8Array;
}

/**
 * The body of a video response: the units in decode order, each as
 * `u32 frame | u8 flags (bit 0: key frame) | u32 length | length bytes`,
 * little-endian.
 */
export function encodeUnits(units: AccessUnit[]): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(units.reduce((s, u) => s + 9 + u.data.length, 0));
  const view = new DataView(out.buffer);
  let at = 0;
  for (const u of units) {
    view.setUint32(at, u.frame, true);
    view.setUint8(at + 4, u.key ? 1 : 0);
    view.setUint32(at + 5, u.data.length, true);
    out.set(u.data, at + 9);
    at += 9 + u.data.length;
  }
  return out;
}

/** Read a video response's body; throws on a truncated one. */
export function decodeUnits(body: Uint8Array): AccessUnit[] {
  const view = new DataView(body.buffer, body.byteOffset, body.byteLength);
  const units: AccessUnit[] = [];
  for (let at = 0; at < body.length; ) {
    if (at + 9 > body.length) throw new Error('video response: a unit header is cut short');
    const length = view.getUint32(at + 5, true);
    if (at + 9 + length > body.length) throw new Error('video response: a unit is cut short');
    units.push({ frame: view.getUint32(at, true), key: (view.getUint8(at + 4) & 1) === 1, data: body.subarray(at + 9, at + 9 + length) });
    at += 9 + length;
  }
  return units;
}

/** The API path of a run, from its store key `runs/<s>/<d>/<version>/<run>`. */
export function runPath(key: string): string {
  return `${API_ROOT}/run/${key.replace(/^runs\//, '')}`;
}
