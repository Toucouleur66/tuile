// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// The flight as composed, copied from the tape into the run's `session.mcap`
// (docs/23-flight-bench.md, section 3.4), keyed by tape frame:
//
//   /flight/segments  tuile.FlightSegments, one message: version (1), period
//                     ("1/60"), frames, segments: [{ index, kind, first_frame,
//                     frames, start_s, end_s }]
//   /flight/frame     tuile.FlightFrame, one message per tape frame: version,
//                     tape_frame, tape_s (s), ground_speed_mps (m/s), agl_m (m),
//                     and more not read here
//
// Passed on per tape frame; the page joins it to the drawn frames through
// `/viewer/pace` `tape_s` (shared/timeline.ts). A kind not known is passed on
// by its name.

import type { McapIndexedReader } from '@mcap/core';
import type { FlightResponse, Segment } from '../../../shared/api.ts';
import { fail, int, num, str } from './decode.ts';
import { jsonMessages } from './session.ts';

export const SEGMENTS_TOPIC = '/flight/segments';
export const FLIGHT_FRAME_TOPIC = '/flight/frame';
export const FLIGHT_TOPICS = [SEGMENTS_TOPIC, FLIGHT_FRAME_TOPIC] as const;

function decodeSegments(value: Record<string, unknown>): Segment[] {
  const list = value.segments;
  if (!Array.isArray(list) || !list.length) return fail(`${SEGMENTS_TOPIC} needs a non-empty segments array`);
  return list.map((s: unknown, i) => {
    if (typeof s !== 'object' || s === null) return fail(`${SEGMENTS_TOPIC} segment ${i} is not an object`);
    const v = s as Record<string, unknown>;
    return { kind: str(v, 'kind', SEGMENTS_TOPIC), start_s: num(v, 'start_s', SEGMENTS_TOPIC), end_s: num(v, 'end_s', SEGMENTS_TOPIC) };
  });
}

/** The flight per tape frame, or null when the session has neither topic. A session with one and not the other is refused. */
export async function readFlight(reader: McapIndexedReader): Promise<FlightResponse> {
  const segments: Record<string, unknown>[] = [];
  const rows: { tape_frame: number; tape_s: number; ground_speed_mps: number; agl_m: number }[] = [];
  for await (const { topic, value } of jsonMessages(reader, FLIGHT_TOPICS)) {
    if (topic === SEGMENTS_TOPIC) {
      segments.push(value);
      continue;
    }
    rows.push({
      tape_frame: int(value, 'tape_frame', FLIGHT_FRAME_TOPIC),
      tape_s: num(value, 'tape_s', FLIGHT_FRAME_TOPIC),
      ground_speed_mps: num(value, 'ground_speed_mps', FLIGHT_FRAME_TOPIC),
      agl_m: num(value, 'agl_m', FLIGHT_FRAME_TOPIC),
    });
  }
  if (!segments.length && !rows.length) return null;
  if (!segments.length || !rows.length) return fail(`the session has ${segments.length ? SEGMENTS_TOPIC : FLIGHT_FRAME_TOPIC} without ${segments.length ? FLIGHT_FRAME_TOPIC : SEGMENTS_TOPIC}`);
  if (segments.length !== 1) fail(`${SEGMENTS_TOPIC} has ${segments.length} messages: it is written once`);
  rows.sort((a, b) => a.tape_frame - b.tape_frame);
  return {
    segments: decodeSegments(segments[0]),
    tape_s: rows.map((r) => r.tape_s),
    ground_speed_mps: rows.map((r) => r.ground_speed_mps),
    agl_m: rows.map((r) => r.agl_m),
  };
}
