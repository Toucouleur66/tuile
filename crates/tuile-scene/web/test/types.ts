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

// @ts-expect-error a word the model does not read
export const stars: Document = { scene: 0, sky: { stars: "maybe" } };
// @ts-expect-error a key the model does not know
export const typo: Document = { scene: 0, look: { contrst: 1 } };
// @ts-expect-error a pair is a time and a value, not a list
export const pair: ExprNumber = { keys: [[0, 1, 2]] };
// @ts-expect-error the language has no null
export const nothing: Document = { scene: 0, look: { contrast: null } };
