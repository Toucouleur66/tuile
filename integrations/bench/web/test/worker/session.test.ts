// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// A run's timeline as the page builds it: the worker reads the session.mcap
// from a bucket in memory and answers the API; the page assembles the
// timeline from the windows it is given (src/lib/client.ts,
// shared/timeline.ts).

import assert from 'node:assert/strict';
import { test } from 'vitest';
import type { SessionInput } from '../../samples/session-writer.ts';
import { type Timeline } from '../../shared/timeline.ts';
import { loadRun } from '../../src/lib/client.ts';
import { readManifest } from '../../worker/src/mcap/manifest.ts';
import { openSession } from '../../worker/src/mcap/session.ts';
import { readSummary } from '../../worker/src/mcap/summary.ts';
import { apiFetch } from './api-harness.ts';
import { memoryBucket } from './memory-bucket.ts';
import { anomaliesFor, FRAMES, session } from './sessions.ts';

const KEY = 'runs/s/d/v1/r1';

async function derive(over: Partial<SessionInput> = {}): Promise<Timeline> {
  const { bucket } = memoryBucket({ [`${KEY}/session.mcap`]: await session(over) });
  return (await loadRun(KEY, apiFetch(bucket))).timeline;
}

test('the timeline of a session: drawn frames from /viewer/pace, wall instants from /viewer/frame by step', async () => {
  const tl = await derive();
  assert.equal(tl.frames, 6);
  assert.deepEqual(tl.step, [3, 5, 7, 7, 9, 11]);
  assert.deepEqual(tl.tape_s, FRAMES.map((f) => f.tape_s));
  // Frames 2 and 3 were drawn on one step: they share its wall instant.
  const wall = [0, 0.05, 0.1, 0.1, 0.2, 0.25];
  tl.wall_s.forEach((w, i) => assert.ok(Math.abs(w - wall[i]) < 1e-6, `wall_s[${i}] = ${w}`));
  // A frame lasts until the next one; the last one, the manifest's wall period.
  assert.ok(Math.abs(tl.frame_s[0] - 0.05) < 1e-6);
  assert.equal(tl.frame_s[2], 0);
  assert.equal(tl.frame_s[5], 0.05);
  assert.equal(tl.pace, 'wall');
  assert.equal(tl.valid, true);
});

test('the strips come in the summary\'s detector order, the default without a summary', async () => {
  assert.deepEqual((await derive()).detector_order, ['flicker', 'holes', 'download_delay', 'texture_change', 'vertex_change']);
  assert.deepEqual((await derive({ summary: undefined })).detector_order, ['holes', 'download_delay', 'flicker', 'texture_change', 'vertex_change']);
});

test('the anomalies are read from /anomalies, one row per frame per detector; unknown detectors and fields ignored', async () => {
  const c = (await derive()).checked;
  assert.ok(c);
  assert.deepEqual(c.detectors.flicker?.fraction, [0, 0, 0.25, 0, 0, 0]);
  assert.deepEqual(c.holes_fraction, [0, 0, 0, 0, 0.25, 0]);
  assert.deepEqual(c.download_delay_s, [0, 0.4, 0, 0, 0, 0]);
  assert.deepEqual(c.download_waiting, [0, 2, 0, 0, 0, 0]);
  assert.deepEqual(c.detectors.flicker?.magnitude, [null, null, 3, null, null, null]);
  assert.equal(Object.keys(c.detectors).includes('a_future_detector'), false);
});

test('a session without /anomalies is shown unchecked; one with a missing row is refused', async () => {
  assert.equal((await derive({ anomalies: undefined })).checked, null);
  await assert.rejects(derive({ anomalies: anomaliesFor(6).filter((r) => !(r.frame === 3 && r.detector === 'texture_change')) }), /no texture_change row for frame 3/);
  await assert.rejects(derive({ anomalies: anomaliesFor(6, { skip: 'holes' }) }), /no holes rows/);
});

test('the flight: segments from /flight/segments, tracks from /flight/frame at each drawn frame\'s tape instant', async () => {
  const tl = await derive();
  assert.deepEqual(tl.segments?.map((s) => s.kind), ['path', 'flyover']);
  assert.equal(tl.segments?.[1].start_s, 6 / 60);
  // Frame 1 is at tape frame 2: 20 m/s; frame 3 between tape frames 4 and 5.
  assert.ok(Math.abs((tl.ground_speed_mps?.[1] ?? 0) - 20) < 1e-9);
  assert.ok(Math.abs((tl.agl_m?.[3] ?? 0) - (500 - 4 - 0.06)) < 1e-6);
  const none = await derive({ flight: undefined });
  assert.equal(none.segments, undefined);
  assert.equal(none.ground_speed_mps, undefined);
});

test('a session lacking a required topic is refused with a readable error', async () => {
  await assert.rejects(derive({ without: ['/viewer/pace'] }), /session\.mcap: the topic \/viewer\/pace is missing/);
  await assert.rejects(derive({ without: ['/viewer/frame'] }), /session\.mcap: the topic \/viewer\/frame is missing/);
});

test('a message version the page does not read is refused, naming it', async () => {
  // The page asks for the timeline, the anomalies and the flight at once: the
  // first topic refused names itself.
  await assert.rejects(derive({ version: 2 }), /\/[a-z/]+ version 2 is not one this page reads \(it reads 1\)/);
});

test('the manifest and the summary are metadata records reached through the summary section; an unknown record schema is refused', async () => {
  const { bucket, served } = memoryBucket({ [`${KEY}/session.mcap`]: await session() });
  const s = await openSession(bucket, KEY);
  const before = served.bytes;
  const m = await readManifest(s.reader);
  assert.equal(m?.scenario.name, 's');
  assert.equal(((await readSummary(s.reader)) as { run: string }).run, 'r1');
  // One small ranged read each, nothing of the data section's chunks.
  assert.equal(served.whole, 0);
  assert.ok(served.bytes - before < 2000, `records cost ${served.bytes - before} bytes`);
  const other = memoryBucket({ [`${KEY}/session.mcap`]: await session({ recordSchema: '2' }) });
  await assert.rejects(async () => readManifest((await openSession(other.bucket, KEY)).reader), /schema 2: this page reads schema 1/);
});
