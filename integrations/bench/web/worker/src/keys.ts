// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// The store keys the API names: a scenario, a digest, a run. Every segment is
// checked, so a request can never reach another key of the bucket (no tape, no
// corridor archive, no traversal).

const SEGMENT = /^[A-Za-z0-9._-]+$/;

/** A key segment: letters, digits, `.`, `_`, `-`; never `.` or `..`. */
export function validSegment(s: unknown): s is string {
  return typeof s === 'string' && s.length <= 128 && SEGMENT.test(s) && s !== '.' && s !== '..';
}

/** The store key `runs/<s>/<d>/<version>/<run>` of the four segments of a run's API path, or null when one is not valid. */
export function runKey(segments: string[]): string | null {
  return segments.length === 4 && segments.every(validSegment) ? `runs/${segments.join('/')}` : null;
}
