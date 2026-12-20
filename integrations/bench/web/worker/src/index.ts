// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// The bench's edge worker: serves the comparison page and the read-only API
// the page reads runs through (shared/api.ts). All reading of a run's
// `session.mcap` happens here, by ranged reads of the bucket binding
// (mcap/); the store's bytes are never served as such. It sits behind an
// access policy and verifies the token the policy hands it on EVERY request,
// the page's own files included. No access key is in it: the bucket is a
// binding.
//
// Bindings: BUCKET (the object store), ASSETS (the page), vars ACCESS_TEAM
// (`<name>.cloudflareaccess.com`) and ACCESS_AUD (the application's audience tag).

import { API_ROOT, VIDEO_HEADERS, VIDEO_TYPE, encodeUnits, type RunResponse } from '../../shared/api.ts';
import { signingKeys, tokenKid, verifyAccessToken } from './access.ts';
import type { Env } from './env.ts';
import { runKey, validSegment } from './keys.ts';
import { ANOMALY_TOPIC, readAnomaliesWindow } from './mcap/anomalies.ts';
import { NotInStore } from './mcap/bucket.ts';
import { FLIGHT_TOPICS, readFlight } from './mcap/flight.ts';
import { readManifest } from './mcap/manifest.ts';
import { carriesManifest, hasTopic, NotMcap, openSession, readTimelineWindow, windowCount, type Session } from './mcap/session.ts';
import { VIDEO_TOPIC, videoAnswer } from './mcap/video.ts';
import { listRuns, listScenarios, openRun, runEntry, Unfinished } from './runs.ts';

type FetchFn = Parameters<typeof signingKeys>[3];

const NO_STORE = 'no-store';
/** A finished run never changes: its responses are immutable. Private: they sit behind the access policy. */
export const IMMUTABLE = 'private, max-age=31536000, immutable';

const text = (status: number, body: string, extra: Record<string, string> = {}) =>
  new Response(body, { status, headers: { 'content-type': 'text/plain; charset=utf-8', 'cache-control': NO_STORE, ...extra } });

const json = (status: number, body: unknown, cache = NO_STORE, extra: Record<string, string> = {}) =>
  new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json', 'cache-control': cache, ...extra } });

const problem = (status: number, message: string) => json(status, { error: message });

async function authorize(request: Request, env: Env, fetchFn?: FetchFn): Promise<Response | null> {
  if (!env.ACCESS_TEAM || !env.ACCESS_AUD) return text(500, 'access policy is not configured');
  const token = request.headers.get('cf-access-jwt-assertion');
  if (!token) return text(401, 'an access token is required');
  const now = Math.floor(Date.now() / 1000);
  try {
    const keys = await signingKeys(env.ACCESS_TEAM, tokenKid(token), now, fetchFn);
    await verifyAccessToken(token, { keys, team: env.ACCESS_TEAM, aud: env.ACCESS_AUD, now });
    return null;
  } catch (e) {
    return text(403, `access token refused: ${(e as Error).message}`);
  }
}

/** A bad request: a status and a readable message. */
class Refused extends Error {
  readonly status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

const count = (s: string, what: string): number => {
  if (!/^\d{1,9}$/.test(s)) throw new Refused(400, `${what} must be a non-negative integer`);
  return Number(s);
};

/** What the session's reading cost, for the response's `x-bench-read` header: ranged reads and bytes. */
const cost = (s: Session) => ({ 'x-bench-read': `${s.readable.requests} ${s.readable.bytes}` });

/** Open a finished run's session for a route below the run: unfinished runs are not served. */
async function finished(env: Env, key: string): Promise<Session> {
  const session = await openSession(env.BUCKET, key);
  if (!carriesManifest(session.reader)) throw new Unfinished(`${key}: its session.mcap has no manifest: the run is unfinished`);
  return session;
}

/** The routes below `/api/v1/run/<s>/<d>/<v>/<r>`: `rest` is what follows. */
async function runRoute(env: Env, key: string, rest: string[], url: URL): Promise<Response> {
  if (!rest.length) {
    const run = await openRun(env.BUCKET, key);
    const r = run.session.reader;
    const body: RunResponse = {
      ...runEntry(key, run),
      key,
      windows: windowCount(r),
      checked: hasTopic(r, ANOMALY_TOPIC),
      flight: FLIGHT_TOPICS.some((t) => hasTopic(r, t)),
      video: hasTopic(r, VIDEO_TOPIC),
    };
    return json(200, body, IMMUTABLE, cost(run.session));
  }
  const [what, arg] = rest;
  if ((what === 'timeline' || what === 'anomalies') && rest.length === 2) {
    const w = count(arg, 'the window');
    const s = await finished(env, key);
    const windows = windowCount(s.reader);
    if (w >= windows) throw new Refused(404, `the run has ${windows} windows`);
    const body = what === 'timeline' ? await readTimelineWindow(s.reader, w) : await readAnomaliesWindow(s.reader, w);
    return json(200, body, IMMUTABLE, cost(s));
  }
  if (what === 'flight' && rest.length === 1) {
    const s = await finished(env, key);
    return json(200, await readFlight(s.reader), IMMUTABLE, cost(s));
  }
  if (what === 'video' && rest.length === 2) {
    const n = count(arg, 'the frame');
    const after = url.searchParams.has('after') ? count(url.searchParams.get('after') ?? '', 'after') : -1;
    const s = await finished(env, key);
    if (!hasTopic(s.reader, VIDEO_TOPIC)) throw new Refused(404, `session.mcap has no ${VIDEO_TOPIC} topic: the run kept no pictures`);
    const manifest = await readManifest(s.reader);
    const answer = await videoAnswer(s.reader, n, manifest?.capture?.gop, after);
    const body = encodeUnits(answer.units.map((u) => ({ frame: u.frame, key: u.keyframe, data: u.data })));
    return new Response(body, {
      headers: { 'content-type': VIDEO_TYPE, 'cache-control': IMMUTABLE, [VIDEO_HEADERS.codec]: answer.codec, [VIDEO_HEADERS.reset]: answer.reset ? '1' : '0', ...cost(s) },
    });
  }
  throw new Refused(404, 'no such route');
}

/** The API, once the access check has passed. */
export async function api(env: Env, url: URL): Promise<Response> {
  const parts = url.pathname.slice(API_ROOT.length + 1).split('/');
  try {
    if (parts[0] === 'scenarios' && parts.length === 1) return json(200, await listScenarios(env.BUCKET));
    if (parts[0] === 'runs' && parts.length === 1) {
      const scenario = url.searchParams.get('scenario');
      const digest = url.searchParams.get('digest');
      if (!validSegment(scenario) || !validSegment(digest)) throw new Refused(400, 'scenario and digest are required, as key segments');
      return json(200, await listRuns(env.BUCKET, scenario, digest));
    }
    if (parts[0] === 'run' && parts.length >= 5) {
      const key = runKey(parts.slice(1, 5));
      if (!key) throw new Refused(400, 'a run is <scenario>/<digest>/<version>/<run>, as key segments');
      return await runRoute(env, key, parts.slice(5), url);
    }
    throw new Refused(404, 'no such route');
  } catch (e) {
    if (e instanceof Refused) return problem(e.status, e.message);
    if (e instanceof NotInStore || e instanceof Unfinished || e instanceof NotMcap) return problem(404, e.message);
    // A finished session that does not read as the contract says.
    return problem(422, (e as Error).message);
  }
}

/** The Workers cache, where the platform has one. */
function edgeCache(): Cache | null {
  const c = (globalThis as { caches?: { default?: Cache } }).caches;
  return c?.default ?? null;
}

/** An immutable response from the Workers cache, or computed and kept there. The access check runs before every lookup. */
async function cached(url: URL, compute: () => Promise<Response>): Promise<Response> {
  const cache = edgeCache();
  const key = new Request(url.toString());
  const hit = cache ? await cache.match(key) : undefined;
  if (hit) {
    const res = new Response(hit.body, hit);
    res.headers.set('cache-control', IMMUTABLE);
    res.headers.set('x-bench-cache', 'hit');
    return res;
  }
  const res = await compute();
  if (cache && res.status === 200 && res.headers.get('cache-control') === IMMUTABLE) {
    // The cache does not keep a `private` response: its copy is marked public; it is only ever served from here.
    const copy = new Response(res.clone().body, res);
    copy.headers.set('cache-control', 'public, max-age=31536000, immutable');
    await cache.put(key, copy);
  }
  const out = new Response(res.body, res);
  out.headers.set('x-bench-cache', 'miss');
  return out;
}

export async function handle(request: Request, env: Env, fetchFn?: FetchFn): Promise<Response> {
  const denied = await authorize(request, env, fetchFn);
  if (denied) return denied;
  if (request.method !== 'GET' && request.method !== 'HEAD') return text(405, 'read-only', { allow: 'GET, HEAD' });
  const url = new URL(request.url);
  if (url.pathname !== API_ROOT && !url.pathname.startsWith(`${API_ROOT}/`)) return env.ASSETS.fetch(request);
  const res = url.pathname.startsWith(`${API_ROOT}/run/`) ? await cached(url, () => api(env, url)) : await api(env, url);
  return request.method === 'HEAD' ? new Response(null, res) : res;
}

export default {
  fetch: (request: Request, env: Env) => handle(request, env),
};
