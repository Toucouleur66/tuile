// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// The run's summary: the MCAP metadata record `tuile.bench.summary` of its
// `session.mcap` (docs/23-flight-bench.md, section 3.7), of the same form as
// the manifest's (manifest.ts). Passed on to the page as it is: its figures
// are read field by field there (src/lib/figures.ts), its `detector_order`
// orders the strips (shared/timeline.ts).

import type { McapIndexedReader } from '@mcap/core';
import { readRecord } from './manifest.ts';

export const SUMMARY_RECORD = 'tuile.bench.summary';

/** The run's summary, or null when the checker has not written one. */
export async function readSummary(reader: McapIndexedReader): Promise<unknown> {
  return readRecord(reader, SUMMARY_RECORD);
}
