// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev
//
// Compiled by `npm run check`, never run: the declarations derived from the
// model accept what it reads and refuse, by shape, what it refuses.

import { check, type Document, type ExprNumber } from "@lapoule-dev/tuile-scene";

const clarity: ExprNumber = { keys: [[0, 0.4], [3600, 0.85]] };

export const evening: Document = {
  scene: 0,
  time: { at: "2026-06-21T18:30:00+02:00" },
  sky: { sun: { azimuth_deg: { keys: [[0, 250], [60, 260]] }, elevation_deg: 12 }, stars: "on" },
  atmosphere: { use: "clear", clarity },
  look: { exposure_ev: "auto", contrast: 1.05, white_balance: [1, 0.95, 0.9] },
};

export const digest: string = check(evening).digest;

// The camera's forms: a follow on a line timed by stops, a clock stated as
// dates, keys that pass, a turn from where the heading is, a gaze above the
// subject, a field over time.
export const flyover: Document = {
  scene: 0,
  time: {
    at: "2026-06-21T06:30:00+02:00",
    pace: { keys: [[0, 0, "pass"], [8, "2026-06-21T07:30:00+02:00"]] },
  },
  camera: {
    follow: {
      subject: {
        timed: {
          of: { line: [[6.208, 45.837, 494], [6.265, 45.845, 1685]] },
          stops: [[0, "2026-06-21T06:30:00+02:00"], [{ along_m: 900 }, 3600], [1, 16200]],
        },
      },
      heading_deg: { turn: { from_deg: { keys: [[0, 60], [14, 70]] }, start_s: 14, rate_deg_s: 8 } },
      pitch_deg: { keys: [[0, 26.6, "pass"], [8, 29.1, "pass"], [14, 71.6]] },
      distance_m: 1030,
      look_at: { offset: { of: "subject", up_m: 210 } },
    },
    field_deg: { keys: [[0, 50], [14, 45, "smooth"], [24, 55]] },
  },
};

export const flyoverDigest: string = check(flyover).digest;

// A film's forms: parts named once, spans one after another, the course of a
// walk, a turn that goes on from it, a clearance, a route, and a name shown as
// the walk passes. The second place has no name, and needs none.
export const film: Document = {
  scene: 0,
  define: {
    route: { line: [[6.208, 45.837, 494], [6.265, 45.845, 1685]] },
    walk: { timed: { of: { ref: "route" }, stops: [[0, 0], [1, 16200]] } },
    summit: { lon: 6.239, lat: 45.841, height_m: 2351, name: "The summit" },
    hut: { lon: 6.22, lat: 45.84, height_m: 900 },
  },
  time: { chapters: { turn: 14, end: 24 } },
  camera: {
    then: [
      {
        follow: {
          subject: { ref: "walk" },
          heading_deg: { course: { of: { ref: "walk" }, over_m: 600 } },
          pitch_deg: 27,
          distance_m: 1342,
        },
        until: "turn",
      },
      {
        follow: { subject: { ref: "walk" }, heading_deg: { turn: { rate_deg_s: 8 } }, pitch_deg: 31, distance_m: 2915 },
        until: "end",
      },
    ],
    blend_s: 2,
    clear: { clearance_m: 60, level: 12, smooth_s: 1 },
  },
  layers: [
    { name: "way", kind: "trail", from: { ref: "walk" }, width_ln: 4, colour: "#f2c14e" },
    {
      name: "summit",
      kind: "text",
      from: { ref: "summit" },
      text: { get: "name" },
      size_ln: 32,
      colour: "#ffffff",
      visible: { near: { ref: "walk" }, within_m: 150, for_s: 3 },
    },
    { name: "hut", kind: "text", from: { ref: "hut" }, text: { get: "name" }, size_ln: 32, colour: "#ffffff" },
  ],
};

export const filmDigest: string = check(film).digest;

// @ts-expect-error a word the model does not read
export const stars: Document = { scene: 0, sky: { stars: "maybe" } };
// @ts-expect-error a key the model does not know
export const typo: Document = { scene: 0, look: { contrst: 1 } };
// @ts-expect-error a key is a time, a value and maybe an ease, never a third number
export const pair: ExprNumber = { keys: [[0, 1, 2]] };
// @ts-expect-error an ease is a word of the language
export const glide: ExprNumber = { keys: [[0, 1, "glide"]] };
// @ts-expect-error a gaze starts from the subject or a place, never the eye
export const eye: Document = { scene: 0, camera: { follow: { subject: { lon: 0, lat: 0, height_m: 0 }, heading_deg: 0, pitch_deg: 0, distance_m: 1, look_at: { offset: { of: "eye" } } } } };
// @ts-expect-error the language has no null
export const nothing: Document = { scene: 0, look: { contrast: null } };
