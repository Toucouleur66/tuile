// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// File serving with byte ranges, prefix listing over a directory, and the
// worker's API answered from a directory. Used by the development server,
// `astro dev` and the sample generator.

import { createReadStream } from 'node:fs';
import { open, readdir, stat } from 'node:fs/promises';
import { parseRange } from './range.mjs';
import { extname, join, normalize, sep } from 'node:path';

const TYPES = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript; charset=utf-8',
  '.mjs': 'text/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json',
  '.mcap': 'application/octet-stream',
  '.svg': 'image/svg+xml',
  '.toml': 'text/plain; charset=utf-8',
};

/** Resolve `rel` under `root`, or null when it escapes it. */
export function resolveUnder(root, rel) {
  const full = normalize(join(root, rel));
  return full === root || full.startsWith(root + sep) ? full : null;
}

/** Serve one file, honouring a byte range. */
export async function serveFile(req, res, full) {
  let info;
  try {
    info = await stat(full);
  } catch {
    res.writeHead(404).end('not found');
    return;
  }
  if (!info.isFile()) {
    res.writeHead(404).end('not found');
    return;
  }
  const headers = {
    'content-type': TYPES[extname(full)] ?? 'application/octet-stream',
    'accept-ranges': 'bytes',
    'cache-control': 'no-store',
  };
  const range = parseRange(req.headers.range, info.size);
  if (range === 'bad') {
    res.writeHead(416, { 'content-range': `bytes */${info.size}` }).end();
    return;
  }
  if (range) {
    res.writeHead(206, {
      ...headers,
      'content-range': `bytes ${range.start}-${range.end}/${info.size}`,
      'content-length': range.end - range.start + 1,
    });
    if (req.method === 'HEAD') return void res.end();
    createReadStream(full, { start: range.start, end: range.end }).pipe(res);
    return;
  }
  res.writeHead(200, { ...headers, 'content-length': info.size });
  if (req.method === 'HEAD') return void res.end();
  createReadStream(full).pipe(res);
}

/**
 * List by prefix with `/` as the delimiter, as an object store does. The
 * prefix is a directory key ending in `/` (or empty). Answers
 * `{ prefix, prefixes: [...], objects: [{ key, size }] }`.
 */
export async function listPrefix(root, prefix) {
  const dir = resolveUnder(root, prefix);
  if (dir === null) return null;
  let entries;
  try {
    entries = await readdir(dir, { withFileTypes: true });
  } catch {
    return { prefix, prefixes: [], objects: [] };
  }
  const prefixes = [];
  const objects = [];
  for (const e of entries.sort((a, b) => (a.name < b.name ? -1 : 1))) {
    if (e.isDirectory()) prefixes.push(`${prefix}${e.name}/`);
    else if (e.isFile()) objects.push({ key: `${prefix}${e.name}`, size: (await stat(join(dir, e.name))).size });
  }
  return { prefix, prefixes, objects };
}

/**
 * The worker's object-store binding over the directory `root`, read-only:
 * `head`, a ranged `get` and `list` by prefix with a delimiter, as the
 * platform's binding answers them (worker/src/env.ts, `Bucket`). A key that
 * escapes the directory is not in it.
 */
export function directoryBucket(root) {
  const file = async (key) => {
    const full = resolveUnder(root, key);
    if (full === null) return null;
    try {
      const info = await stat(full);
      return info.isFile() ? { full, size: info.size } : null;
    } catch {
      return null;
    }
  };
  return {
    async head(key) {
      const f = await file(key);
      return f && { size: f.size };
    },
    async get(key, options) {
      const f = await file(key);
      if (!f) return null;
      const handle = await open(f.full, 'r');
      try {
        const offset = options?.range?.offset ?? 0;
        const length = Math.max(0, Math.min(options?.range?.length ?? f.size, f.size - offset));
        const bytes = new Uint8Array(length);
        await handle.read(bytes, 0, length, offset);
        return { size: f.size, arrayBuffer: async () => bytes.buffer };
      } finally {
        await handle.close();
      }
    },
    async list({ prefix, delimiter }) {
      const dir = prefix.endsWith(delimiter) || prefix === '' ? prefix : prefix.slice(0, prefix.lastIndexOf(delimiter) + 1);
      const listing = await listPrefix(root, dir);
      const under = (k) => k.startsWith(prefix);
      return {
        delimitedPrefixes: (listing?.prefixes ?? []).filter(under),
        objects: (listing?.objects ?? []).filter((o) => under(o.key)),
        truncated: false,
      };
    },
  };
}

/**
 * Answer the worker's API (`/api/v1/...`, shared/api.ts) from the directory
 * `root`, with the worker's own code over `directoryBucket(root)`; anything
 * else goes to `next`. No access check: it listens on localhost only. A
 * connect-style middleware, for `astro dev` and the development server.
 */
export function apiMiddleware(root) {
  const bucket = directoryBucket(root);
  const env = { BUCKET: bucket, ASSETS: { fetch: async () => new Response('not found', { status: 404 }) } };
  return async (req, res, next) => {
    const url = new URL(req.url ?? '/', 'http://localhost');
    if (url.pathname !== '/api/v1' && !url.pathname.startsWith('/api/v1/')) return next();
    if (req.method !== 'GET' && req.method !== 'HEAD') return void res.writeHead(405, { allow: 'GET, HEAD' }).end();
    const { api } = await import('./worker/src/index.ts');
    const answer = await api(env, url);
    const headers = Object.fromEntries(answer.headers.entries());
    const body = Buffer.from(await answer.arrayBuffer());
    res.writeHead(answer.status, { ...headers, 'cache-control': 'no-store' });
    res.end(req.method === 'HEAD' ? undefined : body);
  };
}
