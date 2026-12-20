// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// A bucket in memory, answering as the worker's object-store binding does
// (`head`, a ranged `get`, `list` by prefix with `/` as the delimiter), and
// counting what it served. No network.

import type { Bucket, Listed, StoredBody } from '../../worker/src/env.ts';

export interface Served {
  /** `get` calls. */
  gets: number;
  /** `get` calls without a range: whole downloads. */
  whole: number;
  /** Bytes the `get` calls returned. */
  bytes: number;
  /** Each ranged `get`, as `start-end` (inclusive). */
  ranges: string[];
  /** `list` calls. */
  lists: number;
}

export interface MemoryBucket {
  bucket: Bucket;
  served: Served;
}

function body(bytes: Uint8Array, size: number): StoredBody {
  return {
    size,
    httpEtag: `"${size}"`,
    arrayBuffer: async () => bytes.slice().buffer as ArrayBuffer,
  };
}

/** A bucket over `files` (key → bytes). `pageSize` bounds a listing's page, to exercise the cursor. */
export function memoryBucket(files: Record<string, Uint8Array>, { pageSize = 1000 } = {}): MemoryBucket {
  const served: Served = { gets: 0, whole: 0, bytes: 0, ranges: [], lists: 0 };
  const bucket: Bucket = {
    async head(key) {
      const bytes = files[key];
      return bytes ? { size: bytes.length, httpEtag: `"${bytes.length}"` } : null;
    },
    async get(key, options) {
      served.gets += 1;
      const bytes = files[key];
      if (!bytes) return null;
      const range = options?.range;
      if (!range) {
        served.whole += 1;
        served.bytes += bytes.length;
        return body(bytes, bytes.length);
      }
      const end = Math.min(range.offset + range.length, bytes.length);
      served.ranges.push(`${range.offset}-${end - 1}`);
      served.bytes += end - range.offset;
      return body(bytes.subarray(range.offset, end), bytes.length);
    },
    async list({ prefix, delimiter, cursor, limit }) {
      served.lists += 1;
      const prefixes = new Set<string>();
      const objects: { key: string; size: number }[] = [];
      for (const k of Object.keys(files).sort()) {
        if (!k.startsWith(prefix)) continue;
        const rest = k.slice(prefix.length);
        if (rest.includes(delimiter)) prefixes.add(`${prefix}${rest.split(delimiter)[0]}${delimiter}`);
        else objects.push({ key: k, size: files[k].length });
      }
      const all: ({ p: string } | { o: { key: string; size: number } })[] = [...[...prefixes].sort().map((p) => ({ p })), ...objects.map((o) => ({ o }))];
      const from = cursor ? Number(cursor) : 0;
      const size = Math.min(limit ?? pageSize, pageSize);
      const page = all.slice(from, from + size);
      const listed: Listed = {
        delimitedPrefixes: page.flatMap((e) => ('p' in e ? [e.p] : [])),
        objects: page.flatMap((e) => ('o' in e ? [e.o] : [])),
        truncated: from + size < all.length,
      };
      if (listed.truncated) listed.cursor = String(from + size);
      return listed;
    },
  };
  return { bucket, served };
}
