// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// Whether two runs may be set against each other (specification, section 6). Pure.

import type { Manifest } from '../../shared/api.ts';

export interface Verdict {
  ok: boolean;
  reason?: string;
  warnings: string[];
}

/** The fields of a manifest `comparable` reads. */
export type Comparable = Pick<Manifest, 'scenario' | 'host' | 'render'>;

/**
 * Whether two runs may be set against each other. Returns
 * `{ ok, reason?, warnings: [] }`:
 *
 * - not ok (nothing to show): different scenario digest (different flights),
 *   different picture size (no difference picture);
 * - ok with a warning: different GPU or driver. The specification (section 6)
 *   says the page refuses; the owner's decision is to show the pair loudly
 *   marked instead, and to keep any comparison of figures off.
 */
export function comparable(a: Comparable, b: Comparable): Verdict {
  const sa = a.scenario;
  const sb = b.scenario;
  if (sa.name !== sb.name || sa.digest !== sb.digest) {
    return { ok: false, reason: 'the two runs fly different scenarios: their flights do not compare', warnings: [] };
  }
  const [wa, ha] = a.render.viewport;
  const [wb, hb] = b.render.viewport;
  if (wa !== wb || ha !== hb) return { ok: false, reason: `different picture sizes: ${wa}x${ha} against ${wb}x${hb}`, warnings: [] };
  const warnings: string[] = [];
  if (a.host.gpu !== b.host.gpu || a.host.driver !== b.host.driver) {
    warnings.push(
      `DIFFERENT GPU CLASS: "${a.host.gpu}" (${a.host.driver}) against "${b.host.gpu}" (${b.host.driver}). The difference picture mixes hardware with engine changes, and the anomaly figures of the two runs are not comparable.`,
    );
  }
  return { ok: true, warnings };
}
