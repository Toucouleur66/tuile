// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// The edge worker's entry (`handle`), in node: the object store is a bucket in
// memory, the page a stub, the signing-key fetch a local function. The access
// check, the read-only rule, the routes and what they refuse are the worker's
// own code. Not covered here: the platform's own bindings and its cache (the
// worker runs without a cache when the platform gives none).

import assert from 'node:assert/strict';
import { beforeAll, beforeEach, test } from 'vitest';
import { API_ROOT, type RunResponse, type RunsResponse, type ScenariosResponse, type TimelineWindow } from '../../shared/api.ts';
import { resetKeyCache } from '../../worker/src/access.ts';
import { handle, IMMUTABLE } from '../../worker/src/index.ts';
import { runKey, validSegment } from '../../worker/src/keys.ts';
import { envOver } from './api-harness.ts';
import { memoryBucket } from './memory-bucket.ts';
import { session } from './sessions.ts';

const TEAM = 'bench-team.access.test';
const AUD = 'a'.repeat(64);
const b64u = (buf: string | ArrayBuffer) => Buffer.from(typeof buf === 'string' ? buf : new Uint8Array(buf)).toString('base64url');

interface Key {
  jwk: JsonWebKey & { kid: string };
  priv: CryptoKey;
  kid: string;
}

async function makeKey(kid: string): Promise<Key> {
  const pair = await crypto.subtle.generateKey(
    { name: 'RSASSA-PKCS1-v1_5', modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: 'SHA-256' }, true, ['sign', 'verify'],
  );
  const jwk = { ...(await crypto.subtle.exportKey('jwk', pair.publicKey)), kid, alg: 'RS256', use: 'sig' };
  return { jwk, priv: pair.privateKey, kid };
}

async function token(key: Key, over: Record<string, unknown> = {}, header: Record<string, unknown> = {}) {
  const now = Math.floor(Date.now() / 1000);
  const h = b64u(JSON.stringify({ alg: 'RS256', kid: key.kid, typ: 'JWT', ...header }));
  const p = b64u(JSON.stringify({ iss: `https://${TEAM}`, aud: [AUD], exp: now + 600, nbf: now - 10, ...over }));
  const sig = await crypto.subtle.sign('RSASSA-PKCS1-v1_5', key.priv, new TextEncoder().encode(`${h}.${p}`));
  return `${h}.${p}.${b64u(sig)}`;
}

const RUN = 'runs/scen/dig/v1.0-aaaaaaaaaaaa/20261201T100000Z-r1-abcdef';
const RUN_PATH = `${API_ROOT}/run/${RUN.replace(/^runs\//, '')}`;

let good: Key;
let other: Key;
let jwksFetches: string[] = [];
let files: Record<string, Uint8Array>;

const jwksFetch = async (url: string) => {
  jwksFetches.push(url);
  return { ok: true, status: 200, json: async () => ({ keys: [good.jwk] }) };
};

beforeAll(async () => {
  good = await makeKey('good');
  other = await makeKey('good'); // another key under the same kid: a forgery
  const bytes = await session({ manifest: { schema: 1, scenario: { name: 'scen', digest: 'dig' }, run: { id: '20261201T100000Z-r1-abcdef' }, host: { gpu: 'G', driver: 'D' }, render: { viewport: [640, 360], wall_period_s: 0.05 }, capture: { gop: 4 } } });
  files = {
    [`${RUN}/session.mcap`]: bytes,
    // A run the checker has not finished: listed by nobody.
    'runs/scen/dig/v2.0-bbbbbbbbbbbb/20261202T100000Z-r1-123456/session.mcap': await session({ manifest: undefined }),
    // Objects that are not a run: never reachable through the API.
    'scenarios/scen/dig/tape.mcap': new Uint8Array(10),
    'corridors/c/d/layer.pmtiles': new Uint8Array(10),
  };
});

beforeEach(() => {
  resetKeyCache();
  jwksFetches = [];
});

interface CallOptions {
  key?: Key | null;
  method?: string;
  claims?: Record<string, unknown>;
  header?: Record<string, unknown>;
  raw?: string;
  access?: { team?: string; aud?: string };
}

async function call(path: string, { key = good, method = 'GET', claims, header, raw, access = { team: TEAM, aud: AUD } }: CallOptions = {}) {
  const headers: Record<string, string> = {};
  if (raw !== undefined) headers['cf-access-jwt-assertion'] = raw;
  else if (key) headers['cf-access-jwt-assertion'] = await token(key, claims, header);
  const env = envOver(memoryBucket(files).bucket, access);
  return handle(new Request(`http://bench.test${path}`, { method, headers }), env, jwksFetch);
}

test('no token is refused 401, on the API and on the page alike', async () => {
  for (const path of [`${API_ROOT}/scenarios`, RUN_PATH, '/', '/index.html']) {
    assert.equal((await call(path, { key: null })).status, 401, path);
  }
});

test('a token that is not valid is refused 403, whatever is wrong with it', async () => {
  const now = Math.floor(Date.now() / 1000);
  const cases: Record<string, CallOptions> = {
    garbage: { raw: 'not.a.jwt' },
    'forged (another key, same kid)': { key: other },
    'unknown kid': { header: { kid: 'nope' } },
    'wrong audience': { claims: { aud: ['b'.repeat(64)] } },
    'wrong issuer': { claims: { iss: 'https://evil.example' } },
    expired: { claims: { exp: now - 5 } },
    'not yet valid': { claims: { nbf: now + 3600 } },
    'wrong algorithm': { header: { alg: 'none' } },
  };
  for (const [name, c] of Object.entries(cases)) {
    const res = await call(`${API_ROOT}/scenarios`, c);
    assert.equal(res.status, 403, name);
    assert.doesNotMatch(await res.text(), /eyJ/, `${name}: the token is never echoed`);
  }
});

test('the signing keys are fetched once and cached, from the team domain only', async () => {
  for (let i = 0; i < 3; i += 1) assert.equal((await call(`${API_ROOT}/scenarios`)).status, 200);
  assert.deepEqual(jwksFetches, [`https://${TEAM}/cdn-cgi/access/certs`]);
});

test('a worker with no access configuration refuses everything', async () => {
  for (const access of [{}, { team: TEAM }, { aud: AUD }]) {
    assert.equal((await call('/', { access })).status, 500, JSON.stringify(access));
  }
});

test('the page is served through the worker, with a valid token', async () => {
  const res = await call('/index.html');
  assert.equal(res.status, 200);
  assert.equal(await res.text(), 'page /index.html');
});

test('scenarios, and the finished runs of a scenario digest only', async () => {
  const scenarios = (await (await call(`${API_ROOT}/scenarios`)).json()) as ScenariosResponse;
  assert.deepEqual(scenarios, { scenarios: { scen: ['dig'] } });
  const runs = (await (await call(`${API_ROOT}/runs?scenario=scen&digest=dig`)).json()) as RunsResponse;
  assert.deepEqual(Object.keys(runs.versions), ['v1.0-aaaaaaaaaaaa']);
  assert.equal(runs.versions['v1.0-aaaaaaaaaaaa'][0].id, '20261201T100000Z-r1-abcdef');
});

test('a run: what it carries, its windows, its flight, each immutable once finished', async () => {
  const res = await call(RUN_PATH);
  assert.equal(res.status, 200);
  assert.equal(res.headers.get('cache-control'), IMMUTABLE);
  assert.match(res.headers.get('x-bench-read') ?? '', /^\d+ \d+$/);
  const run = (await res.json()) as RunResponse;
  assert.deepEqual([run.key, run.windows, run.checked, run.flight, run.video], [RUN, 1, true, true, true]);
  const w = (await (await call(`${RUN_PATH}/timeline/0`)).json()) as TimelineWindow;
  assert.deepEqual(w.frame, [0, 1, 2, 3, 4, 5]);
  assert.equal((await call(`${RUN_PATH}/timeline/1`)).status, 404);
  assert.equal((await call(`${RUN_PATH}/anomalies/0`)).status, 200);
  assert.equal((await call(`${RUN_PATH}/flight`)).status, 200);
});

test('an unfinished run is not served; a missing one is 404', async () => {
  for (const path of [`${API_ROOT}/run/scen/dig/v2.0-bbbbbbbbbbbb/20261202T100000Z-r1-123456`, `${API_ROOT}/run/scen/dig/v2.0-bbbbbbbbbbbb/20261202T100000Z-r1-123456/timeline/0`, `${API_ROOT}/run/scen/dig/v9/r9`]) {
    const res = await call(path);
    assert.equal(res.status, 404, path);
    assert.ok(((await res.json()) as { error: string }).error, path);
  }
});

test('requests outside the API\'s shapes are refused: bad segments, unknown routes, bad numbers; nothing reaches a tape or a corridor', async () => {
  const cases: [string, number][] = [
    [`${API_ROOT}/runs`, 400],
    [`${API_ROOT}/runs?scenario=..&digest=dig`, 400],
    [`${API_ROOT}/run/scen/dig/..%2F..%2Fcorridors/x`, 400],
    [`${API_ROOT}/run/scen/dig/v1`, 404],
    [`${API_ROOT}/nothing`, 404],
    [`${RUN_PATH}/timeline/-1`, 400],
    [`${RUN_PATH}/video/x`, 400],
    [`${RUN_PATH}/manifest.json`, 404],
    [`${API_ROOT}/run/../scenarios/scen/dig/tape.mcap`, 404],
  ];
  for (const [path, status] of cases) assert.equal((await call(path)).status, status, path);
});

test('the worker is read-only: no write method gets through, and HEAD carries no body', async () => {
  for (const method of ['PUT', 'POST', 'DELETE', 'PATCH']) {
    const res = await call(RUN_PATH, { method });
    assert.equal(res.status, 405, method);
    assert.equal(res.headers.get('allow'), 'GET, HEAD');
  }
  const head = await call(RUN_PATH, { method: 'HEAD' });
  assert.equal(head.status, 200);
  assert.equal((await head.arrayBuffer()).byteLength, 0);
});

test('key rules: a segment is letters, digits, dot, underscore and dash, never a traversal', () => {
  assert.ok(validSegment('v1.0-aaaaaaaaaaaa') && validSegment('20261201T100000Z-r1-abcdef'));
  for (const bad of ['', '.', '..', 'a/b', 'a b', 'x'.repeat(129), null, 3]) assert.ok(!validSegment(bad), String(bad));
  assert.equal(runKey(['s', 'd', 'v', 'r']), 'runs/s/d/v/r');
  assert.equal(runKey(['s', 'd', 'v']), null);
  assert.equal(runKey(['s', '..', 'v', 'r']), null);
});
