// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// The store, as the worker reads it through the bucket binding: scenarios and
// runs listed by prefix with `/` as the delimiter (there is no index file,
// docs/23-flight-bench.md section 3.2), and a run opened from its one file,
// `session.mcap`, by ranges.

import type { Manifest, RunEntry, RunsResponse, ScenariosResponse } from '../../shared/api.ts';
import type { Bucket } from './env.ts';
import { BucketReadable } from './mcap/bucket.ts';
import { sessionFinished } from './mcap/finished.ts';
import { readManifest } from './mcap/manifest.ts';
import { openSession, SESSION_FILE, type Session } from './mcap/session.ts';
import { readSummary } from './mcap/summary.ts';

/** Directories one level under a prefix. */
export async function listChildren(bucket: Bucket, prefix: string): Promise<string[]> {
  const out: string[] = [];
  let cursor: string | undefined;
  do {
    const page = await bucket.list({ prefix, delimiter: '/', cursor, limit: 1000 });
    for (const p of page.delimitedPrefixes) out.push(p.slice(prefix.length).replace(/\/$/, ''));
    cursor = page.truncated ? page.cursor : undefined;
  } while (cursor);
  return out.sort();
}

/** Scenario → digests. */
export async function listScenarios(bucket: Bucket): Promise<ScenariosResponse> {
  const scenarios: Record<string, string[]> = {};
  for (const s of await listChildren(bucket, 'runs/')) scenarios[s] = await listChildren(bucket, `runs/${s}/`);
  return { scenarios };
}

/**
 * Whether a run is finished: two ranged reads of its `session.mcap`
 * (mcap/finished.ts), never the whole file. A run still being written, or
 * without the file, is not.
 */
export async function runFinished(bucket: Bucket, key: string): Promise<boolean> {
  try {
    return await sessionFinished(new BucketReadable(bucket, `${key}/${SESSION_FILE}`));
  } catch {
    return false;
  }
}

/** The run is not finished: its session has no manifest, or is not complete. */
export class Unfinished extends Error {}

export interface OpenRun {
  session: Session;
  manifest: Manifest;
  summary: unknown;
}

/** Open a finished run (`runs/<s>/<d>/<v>/<r>`): its session, manifest and summary records. */
export async function openRun(bucket: Bucket, key: string): Promise<OpenRun> {
  const session = await openSession(bucket, key);
  const manifest = await readManifest(session.reader);
  if (!manifest) throw new Unfinished(`${key}: its session.mcap has no manifest: the run is unfinished`);
  return { session, manifest, summary: await readSummary(session.reader) };
}

/** A run as the listing gives it: id, manifest, summary. */
export function runEntry(key: string, run: OpenRun): RunEntry {
  return { id: run.manifest.run?.id ?? key.split('/').at(-1) ?? key, manifest: run.manifest, summary: run.summary };
}

/** Finished runs of a scenario digest, by version, each with its manifest and summary; runs sorted by id (by start). */
export async function listRuns(bucket: Bucket, scenario: string, digest: string): Promise<RunsResponse> {
  const root = `runs/${scenario}/${digest}/`;
  const versions: Record<string, RunEntry[]> = {};
  for (const version of await listChildren(bucket, root)) {
    const runs: RunEntry[] = [];
    for (const run of await listChildren(bucket, `${root}${version}/`)) {
      const key = `${root}${version}/${run}`;
      if (!(await runFinished(bucket, key))) continue;
      runs.push({ ...runEntry(key, await openRun(bucket, key)), id: run });
    }
    if (runs.length) versions[version] = runs;
  }
  return { versions };
}
