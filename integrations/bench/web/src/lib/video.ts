// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// Frame-exact pictures of a run, decoded with the browser's WebCodecs
// `VideoDecoder` from the access units the worker sends (shared/api.ts,
// `/video/<n>`): from the key frame at or before n, or, when the decoder
// already holds an earlier frame of the same group, only the frames after it.
// A `<video>` seek is not frame-exact and is not used.

import { VIDEO_HEADERS, decodeUnits, runPath } from '../../shared/api.ts';
import { browserFetch, type FetchLike } from './fetch.ts';

const OUTPUT_WAIT_MS = 400;

/** What the page asks the worker for frame n: the path, with `after` when the decoder holds frame `pos` before n. */
export function videoRequest(runKey: string, n: number, pos: number): string {
  return `${runPath(runKey)}/video/${n}${pos >= 0 && pos < n ? `?after=${pos}` : ''}`;
}

/** Frame-exact pictures of a run: frame n is drawn frame n. */
export class VideoSource {
  readonly count: number;
  readonly #run: string;
  readonly #fetch: FetchLike;
  #codec = '';
  #decoder: VideoDecoder | null = null;
  #pos = -1; // the last frame fed, or -1: the decoder needs a key frame
  #waiters = new Map<number, (f: VideoFrame) => void>();
  #chain: Promise<unknown> = Promise.resolve();
  #error: DOMException | null = null;

  private constructor(run: string, frames: number, fetchFn: FetchLike) {
    this.#run = run;
    this.count = frames;
    this.#fetch = fetchFn;
  }

  /** The pictures of the run at store key `run`, of `frames` drawn frames. */
  static open(run: string, frames: number, fetchFn: FetchLike = browserFetch): VideoSource {
    if (typeof VideoDecoder === 'undefined') {
      throw new Error('this browser has no WebCodecs video decoder (VideoDecoder): the comparison cannot decode frames');
    }
    return new VideoSource(run, frames, fetchFn);
  }

  async #configure(codec: string): Promise<VideoDecoder> {
    if (this.#decoder && this.#decoder.state !== 'closed') this.#decoder.close();
    if (codec !== this.#codec) {
      const support = await VideoDecoder.isConfigSupported({ codec });
      if (!support.supported) throw new Error(`this browser cannot decode ${codec}`);
      this.#codec = codec;
    }
    const decoder = new VideoDecoder({
      output: (frame) => {
        const n = Math.round(frame.timestamp / 1000);
        const w = this.#waiters.get(n);
        if (w) {
          this.#waiters.delete(n);
          w(frame);
        } else {
          frame.close();
        }
      },
      error: (e) => {
        this.#error = e;
      },
    });
    decoder.configure({ codec, optimizeForLatency: true });
    this.#decoder = decoder;
    this.#pos = -1;
    return decoder;
  }

  /** Decoded frame n as a `VideoFrame`; the caller closes it. Calls are serialised: the decoder holds the state of one position. */
  frame(n: number): Promise<VideoFrame> {
    if (!(n >= 0 && n < this.count)) return Promise.reject(new RangeError(`frame ${n} is outside 0..${this.count - 1}`));
    const run = this.#chain.then(() => this.#decode(n));
    this.#chain = run.catch(() => {});
    return run;
  }

  async #decode(n: number): Promise<VideoFrame> {
    const live = this.#decoder !== null && this.#decoder.state === 'configured';
    const res = await this.#fetch(videoRequest(this.#run, n, live ? this.#pos : -1));
    if (!res.ok) throw new Error(`frame ${n}: ${((await res.json().catch(() => null)) as { error?: string } | null)?.error ?? `the worker answered ${res.status}`}`);
    const reset = res.headers.get(VIDEO_HEADERS.reset) !== '0';
    const codec = res.headers.get(VIDEO_HEADERS.codec) ?? '';
    const units = decodeUnits(new Uint8Array(await res.arrayBuffer()));
    const decoder = reset || !this.#decoder ? await this.#configure(codec) : this.#decoder;
    const wanted = new Promise<VideoFrame>((resolve) => this.#waiters.set(n, resolve));
    for (const u of units) decoder.decode(new EncodedVideoChunk({ type: u.key ? 'key' : 'delta', timestamp: u.frame * 1000, data: u.data }));
    this.#pos = n;
    const timeout = () => new Promise<null>((r) => setTimeout(() => r(null), OUTPUT_WAIT_MS));
    let frame = await Promise.race([wanted, timeout()]);
    if (!frame) {
      // The decoder holds frames back for lack of more input: flush, which
      // costs a restart from the key frame next time.
      await decoder.flush().catch(() => {});
      this.#pos = -1;
      frame = await Promise.race([wanted, timeout()]);
    }
    this.#waiters.delete(n);
    if (this.#error) {
      const e = this.#error;
      this.#error = null;
      this.#pos = -1;
      throw new Error(`video decode failed: ${e.message}`);
    }
    if (!frame) throw new Error(`the decoder produced no picture for frame ${n}`);
    return frame;
  }

  close(): void {
    if (this.#decoder && this.#decoder.state !== 'closed') this.#decoder.close();
  }
}
