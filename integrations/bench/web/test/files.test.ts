// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

import assert from 'node:assert/strict';
import { mkdtemp, mkdir, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'vitest';
import { apiMiddleware, directoryBucket, listPrefix, resolveUnder } from '../lib-files.mjs';
import type { RunsResponse } from '../shared/api.ts';
import { session } from './worker/sessions.ts';
import { parseRange } from '../range.mjs';

test('byte ranges: closed, open-ended, suffix, and the unsatisfiable', () => {
  assert.deepEqual(parseRange('bytes=0-15', 100), { start: 0, end: 15 });
  assert.deepEqual(parseRange('bytes=90-', 100), { start: 90, end: 99 });
  assert.deepEqual(parseRange('bytes=-10', 100), { start: 90, end: 99 });
  assert.deepEqual(parseRange('bytes=50-500', 100), { start: 50, end: 99 });
  assert.equal(parseRange('bytes=100-', 100), 'bad');
  assert.equal(parseRange('bytes=5-2', 100), 'bad');
  assert.equal(parseRange('bytes=-', 100), 'bad');
  assert.equal(parseRange(undefined, 100), null);
});

test('a path cannot leave the root', () => {
  assert.equal(resolveUnder('/a/b', '../c'), null);
  assert.equal(resolveUnder('/a/b', 'x/../../c'), null);
  assert.equal(resolveUnder('/a/b', 'x/y'), '/a/b/x/y');
});

test('listing by prefix gives the next level, as an object store does', async () => {
  const root = await mkdtemp(join(tmpdir(), 'bench-list-'));
  await mkdir(join(root, 'runs/s/d/v1/r1'), { recursive: true });
  await mkdir(join(root, 'runs/s/d/v2/r2'), { recursive: true });
  await writeFile(join(root, 'runs/s/d/note.txt'), 'x');
  const l = await listPrefix(root, 'runs/s/d/');
  assert.ok(l);
  assert.deepEqual(l.prefixes, ['runs/s/d/v1/', 'runs/s/d/v2/']);
  assert.deepEqual(l.objects, [{ key: 'runs/s/d/note.txt', size: 1 }]);
  assert.deepEqual((await listPrefix(root, 'nothing/'))?.prefixes, []);
  assert.equal(await listPrefix(root, '../'), null);
});

test('a directory read as the worker\'s bucket: head, ranged get, listing by prefix; nothing outside it', async () => {
  const root = await mkdtemp(join(tmpdir(), 'bench-bucket-'));
  await mkdir(join(root, 'runs/s/d/v1/r1'), { recursive: true });
  await writeFile(join(root, 'runs/s/d/v1/r1/session.mcap'), Uint8Array.from({ length: 100 }, (_, i) => i));
  const b = directoryBucket(root);
  assert.deepEqual(await b.head('runs/s/d/v1/r1/session.mcap'), { size: 100 });
  assert.equal(await b.head('runs/s/d/v1/r1/none'), null);
  assert.equal(await b.head('../outside'), null);
  const part = await b.get('runs/s/d/v1/r1/session.mcap', { range: { offset: 90, length: 10 } });
  assert.ok(part);
  assert.deepEqual([...new Uint8Array(await part.arrayBuffer())], [90, 91, 92, 93, 94, 95, 96, 97, 98, 99]);
  const listed = await b.list({ prefix: 'runs/s/', delimiter: '/' });
  assert.deepEqual([listed.delimitedPrefixes, listed.truncated], [['runs/s/d/'], false]);
});

test('the development server answers the worker\'s API from a directory, with the worker\'s own code', async () => {
  const root = await mkdtemp(join(tmpdir(), 'bench-api-'));
  await mkdir(join(root, 'runs/s/d/v1/r1'), { recursive: true });
  await writeFile(join(root, 'runs/s/d/v1/r1/session.mcap'), await session());
  const answer = async (url: string, method = 'GET') => {
    const out: { status?: number; headers?: Record<string, string>; body?: Buffer; next?: boolean } = {};
    const res = {
      writeHead(status: number, headers: Record<string, string> = {}) {
        out.status = status;
        out.headers = headers;
        return res;
      },
      end(body?: Buffer) {
        out.body = body;
      },
    };
    await apiMiddleware(root)({ url, method }, res, () => {
      out.next = true;
    });
    return out;
  };
  const runs = await answer('/api/v1/runs?scenario=s&digest=d');
  assert.equal(runs.status, 200);
  assert.deepEqual(Object.keys((JSON.parse(String(runs.body)) as RunsResponse).versions), ['v1']);
  assert.equal(runs.headers?.['cache-control'], 'no-store');
  assert.equal((await answer('/api/v1/run/s/d/v1/r1/timeline/0')).status, 200);
  assert.equal((await answer('/api/v1/run/s/d/v1/r9')).status, 404);
  assert.equal((await answer('/api/v1/scenarios', 'PUT')).status, 405);
  assert.equal((await answer('/index.html')).next, true);
});
