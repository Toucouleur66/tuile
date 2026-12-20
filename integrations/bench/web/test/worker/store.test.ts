// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// The store as the worker lists and opens it (worker/src/runs.ts), and what
// the page makes of a listing (src/lib/client.ts, src/lib/compare.ts).

import assert from 'node:assert/strict';
import { test } from 'vitest';
import { writeSession } from '../../samples/session-writer.ts';
import { listRuns, loadRun, runMeta } from '../../src/lib/client.ts';
import { comparable, type Comparable } from '../../src/lib/compare.ts';
import { openSession } from '../../worker/src/mcap/session.ts';
import { listScenarios, openRun, runFinished, listRuns as workerListRuns } from '../../worker/src/runs.ts';
import { apiFetch } from './api-harness.ts';
import { memoryBucket } from './memory-bucket.ts';
import { FRAMES, MANIFEST, session, videoFor } from './sessions.ts';

const manifest = (over: Partial<Comparable> = {}): Comparable => ({
  scenario: { name: 's', digest: 'd' },
  host: { gpu: 'G', driver: 'D 1' },
  render: { viewport: [640, 360] },
  ...over,
});

test('a run whose session.mcap is not complete, or carries no manifest, is unfinished and ignored', async () => {
  const done = await session();
  const { bucket } = memoryBucket({
    'runs/s/d/v1/r1/session.mcap': done,
    'runs/s/d/v1/r2/session.mcap': await session({ manifest: undefined }), // the checker has not written the manifest yet
    'runs/s/d/v1/r3/session.mcap': done.subarray(0, done.length - 10), // cut short: no footer
    'runs/s/d/v1/r4/other.bin': done, // no session.mcap at all
    'runs/s/d/v2/r9/session.mcap': new TextEncoder().encode('not an MCAP file at all, but long enough to have a tail of 37 bytes'),
  });
  const listed = await workerListRuns(bucket, 's', 'd');
  assert.deepEqual(Object.keys(listed.versions), ['v1']);
  assert.deepEqual(listed.versions.v1.map((r) => r.id), ['r1']);
  assert.equal(listed.versions.v1[0].manifest.capture?.gop, 4);
  // The page sees the same through the API.
  assert.deepEqual(Object.keys(await listRuns('s', 'd', apiFetch(bucket))), ['v1']);
});

test('scenarios and their digests are listed by prefix, page by page', async () => {
  const one = new Uint8Array(1);
  const files: Record<string, Uint8Array> = {};
  for (let i = 0; i < 5; i += 1) files[`runs/s${i}/d${i}/v/r/session.mcap`] = one;
  files['runs/s0/e0/v/r/session.mcap'] = one;
  const { bucket } = memoryBucket(files, { pageSize: 2 });
  const { scenarios } = await listScenarios(bucket);
  assert.deepEqual(Object.keys(scenarios), ['s0', 's1', 's2', 's3', 's4']);
  assert.deepEqual(scenarios.s0, ['d0', 'e0']);
});

test('a finished run is told with two ranged reads, never a download of the file', async () => {
  const bytes = await session();
  const { bucket, served } = memoryBucket({ 'runs/s/d/v/r/session.mcap': bytes });
  assert.equal(await runFinished(bucket, 'runs/s/d/v/r'), true);
  assert.equal(served.whole, 0);
  assert.equal(served.ranges.length, 2, served.ranges.join(' '));
  assert.ok(served.bytes < bytes.length / 4, `served ${served.bytes} of ${bytes.length}`);
  assert.equal(await runFinished(bucket, 'runs/s/d/v/none'), false);
});

test('opening a run reads its manifest and summary from its one session.mcap; an unfinished or missing run is refused', async () => {
  const { bucket } = memoryBucket({ 'runs/s/d/v/r/session.mcap': await session() });
  const run = await openRun(bucket, 'runs/s/d/v/r');
  assert.equal(run.manifest.run?.id, 'r1');
  assert.equal((run.summary as { run: string }).run, 'r1');
  await assert.rejects(openRun(memoryBucket({}).bucket, 'runs/s/d/v/r'), /not in the store/);
  const unfinished = memoryBucket({ 'runs/s/d/v/r/session.mcap': await session({ manifest: undefined }) });
  await assert.rejects(openRun(unfinished.bucket, 'runs/s/d/v/r'), /unfinished/);
  // Through the API, the page gets the same refusals, by the run's key.
  await assert.rejects(loadRun('runs/s/d/v/r', apiFetch(unfinished.bucket)), /runs\/s\/d\/v\/r: .*unfinished/);
  const noPace = memoryBucket({ 'runs/s/d/v/r/session.mcap': await session({ without: ['/viewer/pace'] }) });
  await assert.rejects(loadRun('runs/s/d/v/r', apiFetch(noPace.bucket)), /the topic \/viewer\/pace is missing/);
});

test('different scenarios or picture sizes cannot be shown; a different GPU is shown with a loud warning', () => {
  assert.deepEqual(comparable(manifest(), manifest()), { ok: true, warnings: [] });
  assert.match(comparable(manifest(), manifest({ scenario: { name: 's', digest: 'other' } })).reason ?? '', /different scenarios/);
  assert.match(comparable(manifest(), manifest({ render: { viewport: [1280, 720] } })).reason ?? '', /picture sizes/);
  for (const host of [{ gpu: 'H', driver: 'D 1' }, { gpu: 'G', driver: 'D 2' }]) {
    const v = comparable(manifest(), manifest({ host }));
    assert.equal(v.ok, true);
    assert.match(v.warnings[0], /DIFFERENT GPU CLASS.*not comparable/);
  }
});

test('run metadata for the repetitions view comes from the listing: validity, reasons, summary, GPU, without reading the run\'s topics', async () => {
  const bytes = await session({ manifest: { ...MANIFEST, validity: { valid: false, reasons: ['readback_full'] } } });
  const { bucket, served } = memoryBucket({ 'runs/s/d/v/r1/session.mcap': bytes });
  const listed = await listRuns('s', 'd', apiFetch(bucket));
  const m = runMeta(listed.v[0]);
  assert.deepEqual([m.id, m.valid, m.reasons, m.host.gpu, (m.summary as { holes: { screen_seconds: number } }).holes.screen_seconds], ['r1', false, ['readback_full'], 'G', 1.5]);
  // Nothing of the run's topics: no byte the listing read lies in a chunk of
  // the data section, whatever share of a small sample its summary section
  // and records are.
  const opened = await openSession(memoryBucket({ 'runs/s/d/v/r1/session.mcap': bytes }).bucket, 'runs/s/d/v/r1');
  const chunks = opened.reader.chunkIndexes.map((c) => [Number(c.chunkStartOffset), Number(c.chunkStartOffset + c.chunkLength) - 1] as const);
  assert.ok(chunks.length > 0, 'the sample has no chunk to keep out of');
  assert.equal(served.whole, 0);
  for (const range of served.ranges) {
    const [from, to] = range.split('-').map(Number);
    const inside = chunks.find(([start, end]) => from <= end && to >= start);
    assert.equal(inside, undefined, `the listing read ${range}, inside the chunk at ${inside?.join('-')}`);
  }
  const noSummary = memoryBucket({ 'runs/s/d/v/r1/session.mcap': await writeSession({ frames: FRAMES, video: videoFor(FRAMES.length), manifest: MANIFEST }) });
  assert.equal(runMeta((await listRuns('s', 'd', apiFetch(noSummary.bucket))).v[0]).summary, null);
});
