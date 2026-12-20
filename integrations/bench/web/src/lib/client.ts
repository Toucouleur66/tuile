// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// The page's side of the worker's API (shared/api.ts): the page reads runs
// only through it, and never a run's `session.mcap` itself.

import {
  API_ROOT,
  runPath,
  type AnomaliesWindow,
  type FlightResponse,
  type Manifest,
  type RunEntry,
  type RunResponse,
  type RunsResponse,
  type ScenariosResponse,
  type TimelineWindow,
} from '../../shared/api.ts';
import { assembleTimeline, type Timeline } from '../../shared/timeline.ts';
import { browserFetch, type FetchLike } from './fetch.ts';

export type { Manifest } from '../../shared/api.ts';

/** GET a JSON route of the API; throws the API's readable error. */
export async function getJson<T>(path: string, fetchFn: FetchLike = browserFetch): Promise<T> {
  const res = await fetchFn(path);
  if (!res.ok) {
    const body = (await res.json().catch(() => null)) as { error?: string } | null;
    throw new Error(body?.error ?? `${path}: the worker answered ${res.status}`);
  }
  return (await res.json()) as T;
}

/** Scenario → digests. */
export async function listScenarios(fetchFn: FetchLike = browserFetch): Promise<Record<string, string[]>> {
  return (await getJson<ScenariosResponse>(`${API_ROOT}/scenarios`, fetchFn)).scenarios;
}

/** Version → its finished runs, each with manifest and summary. */
export async function listRuns(scenario: string, digest: string, fetchFn: FetchLike = browserFetch): Promise<Record<string, RunEntry[]>> {
  const q = new URLSearchParams({ scenario, digest });
  return (await getJson<RunsResponse>(`${API_ROOT}/runs?${q}`, fetchFn)).versions;
}

export interface Run {
  key: string;
  manifest: Manifest;
  summary: unknown;
  timeline: Timeline;
  video: boolean;
}

/** Load a run (`runs/<scenario>/<digest>/<version>/<run>`): its manifest and summary, then its timeline window by window, its anomalies and its flight. */
export async function loadRun(key: string, fetchFn: FetchLike = browserFetch): Promise<Run> {
  const base = runPath(key);
  try {
    const run = await getJson<RunResponse>(base, fetchFn);
    const ws = Array.from({ length: run.windows }, (_, w) => w);
    const [windows, anomalies, flight] = await Promise.all([
      Promise.all(ws.map((w) => getJson<TimelineWindow>(`${base}/timeline/${w}`, fetchFn))),
      run.checked ? Promise.all(ws.map((w) => getJson<AnomaliesWindow>(`${base}/anomalies/${w}`, fetchFn))) : null,
      run.flight ? getJson<FlightResponse>(`${base}/flight`, fetchFn) : null,
    ]);
    return { key, manifest: run.manifest, summary: run.summary, timeline: assembleTimeline(run.manifest, run.summary, windows, anomalies, flight), video: run.video };
  } catch (e) {
    throw new Error(`${key}: ${(e as Error).message}`);
  }
}

export interface RunMeta {
  id: string;
  valid: boolean;
  reasons: string[];
  summary: unknown;
  host: { gpu?: string; driver?: string };
}

/** What the repetitions view needs of a listed run: `{ id, valid, reasons, summary, host }`. */
export function runMeta(entry: RunEntry): RunMeta {
  const m = entry.manifest;
  return { id: m.run?.id ?? entry.id, valid: m.validity?.valid === true, reasons: m.validity?.reasons ?? [], summary: entry.summary, host: m.host };
}
