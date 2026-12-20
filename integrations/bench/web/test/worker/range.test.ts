// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// The worker's ranged reading of a stored object through the bucket binding,
// and the two-read test of a finished session.

import assert from 'node:assert/strict';
import { test } from 'vitest';
import { BucketReadable, NotInStore } from '../../worker/src/mcap/bucket.ts';
import { footerSummaryStart, metadataNames, sessionFinished } from '../../worker/src/mcap/finished.ts';
import { openSession, readTimelineWindow } from '../../worker/src/mcap/session.ts';
import { memoryBucket } from './memory-bucket.ts';
import { session } from './sessions.ts';

const bytes = Uint8Array.from({ length: 5000 }, (_, i) => i % 253);

test('a range read asks for exactly the bytes wanted, and counts them', async () => {
  const { bucket, served } = memoryBucket({ f: bytes });
  const r = new BucketReadable(bucket, 'f');
  assert.equal(await r.size(), 5000n);
  assert.deepEqual(await r.read(100n, 16n), bytes.subarray(100, 116));
  assert.deepEqual(await r.read(4990n, 10n), bytes.subarray(4990));
  assert.deepEqual(served.ranges, ['100-115', '4990-4999']);
  assert.equal(served.whole, 0);
  assert.deepEqual([r.requests, r.bytes], [2, 26]);
});

test('a read past the end is refused, never answered short', async () => {
  const r = new BucketReadable(memoryBucket({ f: bytes }).bucket, 'f');
  await assert.rejects(r.read(4990n, 20n), /past its end/);
});

test('a missing object is a readable error', async () => {
  const r = new BucketReadable(memoryBucket({}).bucket, 'none');
  await assert.rejects(r.size(), NotInStore);
  await assert.rejects(r.size(), /not in the store/);
});

test('reading a run\'s drawn frames reads its topics by ranges, never the whole file', async () => {
  const { bucket, served } = memoryBucket({ 'r/session.mcap': await session() });
  const s = await openSession(bucket, 'r');
  const w = await readTimelineWindow(s.reader, 0);
  assert.equal(w.frame.length, 6);
  assert.equal(served.whole, 0);
  assert.ok(served.ranges.length > 2);
});

test('a finished session: the footer names the summary section, whose metadata index names the manifest', async () => {
  const file = await session();
  const start = footerSummaryStart(file.subarray(file.length - 37));
  assert.ok(start !== null && start > 0n && start < BigInt(file.length));
  assert.deepEqual(metadataNames(file.subarray(Number(start), file.length - 37)).sort(), ['tuile.bench.manifest', 'tuile.bench.summary']);
  const finished = async (f: Uint8Array) => sessionFinished(new BucketReadable(memoryBucket({ f }).bucket, 'f'));
  assert.equal(await finished(file), true);
  // Without the closing magic, or without a footer, the file is unfinished.
  const cut = file.slice();
  cut[cut.length - 1] = 0;
  assert.equal(footerSummaryStart(cut.subarray(cut.length - 37)), null);
  assert.equal(await finished(cut), false);
  // A footer whose summary_start is 0 has no summary section: unfinished.
  const empty = file.slice(file.length - 37);
  empty.fill(0, 9, 17);
  assert.equal(footerSummaryStart(empty), null);
  // A complete file without the manifest record is unfinished.
  assert.equal(await finished(await session({ manifest: undefined })), false);
});
