// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// The checker's per-frame anomalies: the `/anomalies` topic of the run's
// `session.mcap` (docs/23-flight-bench.md, sections 3.4 and 3.7), schema
// `tuile.Anomaly`, JSON, one message per drawn frame per detector, rows of
// zero included. The fields read:
//
//   version (1), frame (drawn frame from 0), detector, pixels, fraction (of
//   the screen), magnitude (number or null), events
//
// Read a window of log time at a time, passed on as columns per detector
// (shared/api.ts, AnomaliesWindow); the page joins them by frame
// (shared/timeline.ts). Detectors and fields not listed are ignored. A
// session without `/anomalies` has not been checked.

import type { McapIndexedReader } from '@mcap/core';
import { DETECTORS, type AnomaliesWindow, type Detector, type DetectorRows } from '../../../shared/api.ts';
import { int, nullableNum, num } from './decode.ts';
import { jsonMessages, windowRange } from './session.ts';

export const ANOMALY_TOPIC = '/anomalies';

const isDetector = (d: unknown): d is Detector => (DETECTORS as readonly unknown[]).includes(d);

/** The `/anomalies` rows of window w, by detector. Throws on a malformed row. */
export async function readAnomaliesWindow(reader: McapIndexedReader, w: number): Promise<AnomaliesWindow> {
  const rows: Partial<Record<Detector, DetectorRows>> = {};
  for await (const { value } of jsonMessages(reader, [ANOMALY_TOPIC], windowRange(w))) {
    if (!isDetector(value.detector)) continue; // a detector this page does not know
    const r = (rows[value.detector] ??= { frame: [], pixels: [], fraction: [], magnitude: [], events: [] });
    r.frame.push(int(value, 'frame', ANOMALY_TOPIC));
    r.pixels.push(int(value, 'pixels', ANOMALY_TOPIC));
    r.fraction.push(num(value, 'fraction', ANOMALY_TOPIC));
    r.magnitude.push(nullableNum(value, 'magnitude', ANOMALY_TOPIC));
    r.events.push(int(value, 'events', ANOMALY_TOPIC));
  }
  return { window: w, rows };
}
