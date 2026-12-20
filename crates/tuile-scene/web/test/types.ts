// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev
//
// Compiled by `npm run check`, never run: the generated types accept what
// the builders write and refuse what the model refuses by shape.

import { direction, keys, physical, scene, type SceneDocument } from "../index.js";

export const evening: SceneDocument = scene({
  time: { at: "2026-06-21T18:30:00+02:00" },
  sky: { sun: direction(keys([0, 250], [60, 260]), 12), stars: "on" },
  atmosphere: { use: "clear", clarity: keys([0, 0.4], [3600, 0.85]) },
  look: { exposure_ev: "auto", contrast: 1.05 },
});

export const air = scene({
  atmosphere: { physical: physical({ planet: { ground_albedo: 0.3 } }) },
});

// @ts-expect-error a word the model does not read
export const stars = scene({ sky: { stars: "maybe" } });
// @ts-expect-error a key the model does not know
export const typo = scene({ look: { contrst: 1 } });
// @ts-expect-error a part that is not in this version
export const camera = scene({ camera: {} });
