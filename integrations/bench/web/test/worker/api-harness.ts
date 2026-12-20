// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// The worker's API over a bucket in memory, as the page's `fetch` sees it:
// the access check left out (worker.test.ts covers it), everything else the
// worker's own code.

import type { Bucket, Env } from '../../worker/src/env.ts';
import { api } from '../../worker/src/index.ts';
import type { FetchLike } from '../../src/lib/fetch.ts';

/** The bindings of a worker over `bucket`, with a page that answers its path. */
export function envOver(bucket: Bucket, access: { team?: string; aud?: string } = {}): Env {
  return {
    BUCKET: bucket,
    ASSETS: { fetch: async (request: Request) => new Response(`page ${new URL(request.url).pathname}`) },
    ACCESS_TEAM: access.team,
    ACCESS_AUD: access.aud,
  };
}

/** The page's `fetch`, answered by the worker's API over `bucket`; counts the calls. */
export function apiFetch(bucket: Bucket): FetchLike & { calls: string[] } {
  const calls: string[] = [];
  const env = envOver(bucket);
  const f = async (path: string) => {
    calls.push(path);
    return api(env, new URL(path, 'http://bench.test'));
  };
  return Object.assign(f, { calls });
}
