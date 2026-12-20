// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// A run's `session.mcap`, read through the bucket binding by ranges with the
// MCAP indexed reader (only the chunks holding the messages asked for are
// fetched), and its drawn frames, a window of steps at a time:
//
//   /viewer/pace    the drawn frames: frame, step, tape instant, pace (required)
//   /viewer/frame   the wall instant of each step that drew: its log time is the
//                   step's stamp (required)
//
// The topics and fields are the engine's own (crates/tuile-tape/src/session.rs,
// crates/tuile-viewer/src/control/log.rs). A window is WINDOW_STEPS steps of
// log time, so the timeline of a long run never needs its data section at once.

import { McapIndexedReader, type IReadable } from '@mcap/core';
import { decompress } from 'fzstd';
import { WINDOW_STEPS, type TimelineWindow } from '../../../shared/api.ts';
import type { Bucket } from '../env.ts';
import { BucketReadable } from './bucket.ts';
import { fail, int, num } from './decode.ts';
import { MANIFEST_RECORD } from './manifest.ts';

/** tuile-tape's frame stamp: a step's log time is `step × NANOS_PER_FRAME` (1/60 s, truncated). */
export const NANOS_PER_FRAME = 16_666_666n;

/** The message version this worker reads on every topic it reads. */
export const VERSION = 1;

export const PACE_TOPIC = '/viewer/pace';
export const FRAME_TOPIC = '/viewer/frame';
const REQUIRED = [PACE_TOPIC, FRAME_TOPIC];

/** The one file of a run. */
export const SESSION_FILE = 'session.mcap';

/** The decompression the engine's writer uses: zstd chunks (the Rust mcap crate's default). */
export const DECOMPRESS = {
  zstd: (buffer: Uint8Array, decompressedSize: bigint) => decompress(buffer, new Uint8Array(Number(decompressedSize))),
};

/** Open an MCAP file through its index. */
export async function openMcap(readable: IReadable, name: string): Promise<McapIndexedReader> {
  try {
    return await McapIndexedReader.Initialize({ readable, decompressHandlers: DECOMPRESS });
  } catch (e) {
    throw new NotMcap(`${name} cannot be read as an indexed MCAP file: ${(e as Error).message}`);
  }
}

/** The file is not a complete, indexed MCAP file. */
export class NotMcap extends Error {}

/** A run's `session.mcap`, open for reading by ranges. */
export interface Session {
  key: string;
  readable: BucketReadable;
  reader: McapIndexedReader;
}

/** Open the `session.mcap` of the run at store key `run` (`runs/<s>/<d>/<v>/<r>`): its footer, summary section and indexes, nothing else. */
export async function openSession(bucket: Bucket, run: string): Promise<Session> {
  const key = `${run}/${SESSION_FILE}`;
  const readable = new BucketReadable(bucket, key);
  return { key, readable, reader: await openMcap(readable, SESSION_FILE) };
}

/** Whether the open session carries the manifest record, written last: without it the run is unfinished. */
export function carriesManifest(reader: McapIndexedReader): boolean {
  return reader.metadataIndexes.some((m) => m.name === MANIFEST_RECORD);
}

/** Whether the session has a topic. */
export function hasTopic(reader: McapIndexedReader, topic: string): boolean {
  for (const c of reader.channelsById.values()) if (c.topic === topic) return true;
  return false;
}

/** The log time range [start, end] of window w. */
export function windowRange(w: number): { startingAt: bigint; endingAt: bigint } {
  const span = BigInt(WINDOW_STEPS) * NANOS_PER_FRAME;
  return { startingAt: BigInt(w) * span, endingAt: BigInt(w + 1) * span - 1n };
}

/** How many windows cover the session's messages. */
export function windowCount(reader: McapIndexedReader): number {
  let end = reader.statistics?.messageEndTime ?? 0n;
  for (const c of reader.chunkIndexes) if (c.messageEndTime > end) end = c.messageEndTime;
  return Number(end / (BigInt(WINDOW_STEPS) * NANOS_PER_FRAME)) + 1;
}

const utf8 = new TextDecoder();

/** One JSON message of the session. */
export interface JsonMessage {
  topic: string;
  logTime: bigint;
  sequence: number;
  value: Record<string, unknown>;
}

/**
 * The messages of `topics` that the file has, in log-time order, JSON-decoded;
 * within `range` when given. Refuses a topic not encoded as JSON, a message
 * that is not a JSON object, and (with `versioned`) a `version` other than 1.
 */
export async function* jsonMessages(reader: McapIndexedReader, topics: readonly string[], range: { startingAt?: bigint; endingAt?: bigint; reverse?: boolean } = {}, versioned = true): AsyncGenerator<JsonMessage> {
  const present: string[] = [];
  for (const channel of reader.channelsById.values()) {
    if (!topics.includes(channel.topic)) continue;
    if (channel.messageEncoding !== 'json') fail(`${channel.topic} is encoded as ${channel.messageEncoding}, not json`);
    present.push(channel.topic);
  }
  if (!present.length) return;
  for await (const m of reader.readMessages({ topics: present, ...range })) {
    const topic = reader.channelsById.get(m.channelId)?.topic ?? '';
    let value: unknown;
    try {
      value = JSON.parse(utf8.decode(m.data));
    } catch {
      return fail(`a ${topic} message is not JSON`);
    }
    if (typeof value !== 'object' || value === null || Array.isArray(value)) return fail(`a ${topic} message is not a JSON object`);
    const v = value as Record<string, unknown>;
    if (versioned && v.version !== VERSION) fail(`${topic} version ${String(v.version)} is not one this page reads (it reads ${VERSION}): update the page, or the writer`);
    yield { topic, logTime: m.logTime, sequence: m.sequence, value: v };
  }
}

/** Refuse a session without the topics every bench run writes. */
export function requireTopics(reader: McapIndexedReader): void {
  for (const t of REQUIRED) {
    if (!hasTopic(reader, t)) fail(`the topic ${t} is missing: it is written for every drawn frame of a bench run, and the page cannot place the frames without it`);
  }
}

/**
 * The drawn frames of window w, in frame order: from `/viewer/pace` (frame,
 * step, tape instant, pace) and the `/viewer/frame` of each frame's step (its
 * wall instant; frames drawn on one step share it).
 */
export async function readTimelineWindow(reader: McapIndexedReader, w: number): Promise<TimelineWindow> {
  requireTopics(reader);
  const paces: { frame: number; step: number; tape_s: number; pace: string | null }[] = [];
  const walls = new Map<number, number>();
  for await (const m of jsonMessages(reader, REQUIRED, windowRange(w))) {
    const v = m.value;
    if (m.topic === FRAME_TOPIC) {
      walls.set(Number(m.logTime / NANOS_PER_FRAME), num(v, 'wall', FRAME_TOPIC));
      continue;
    }
    const frame = int(v, 'frame', PACE_TOPIC);
    if (v.tape_s === undefined) fail(`${PACE_TOPIC} frame ${frame} has no tape_s: the run did not fly a tape that states its period`);
    paces.push({ frame, step: int(v, 'step', PACE_TOPIC), tape_s: num(v, 'tape_s', PACE_TOPIC), pace: typeof v.pace === 'string' ? v.pace : null });
  }
  paces.sort((a, b) => a.frame - b.frame);
  return {
    window: w,
    frame: paces.map((p) => p.frame),
    step: paces.map((p) => p.step),
    tape_s: paces.map((p) => p.tape_s),
    wall: paces.map((p) => walls.get(p.step) ?? fail(`${FRAME_TOPIC} has no message for step ${p.step} (drawn frame ${p.frame})`)),
    pace: paces.map((p) => p.pace),
  };
}
