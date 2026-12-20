// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// An object of the store read by byte ranges through the bucket binding, as
// the MCAP indexed reader asks for them: a ranged `get` each time, never the
// whole object in memory. Counts what it read, so a response can say what it
// cost.

import type { IReadable } from '@mcap/core';
import type { Bucket } from '../env.ts';

export class BucketReadable implements IReadable {
  readonly key: string;
  readonly #bucket: Bucket;
  #size: Promise<bigint> | null = null;
  /** Ranged reads made, and the bytes they brought. */
  requests = 0;
  bytes = 0;

  constructor(bucket: Bucket, key: string) {
    this.#bucket = bucket;
    this.key = key;
  }

  /** The object's size, from its metadata, asked once. Throws `NotInStore` when there is no such object. */
  size(): Promise<bigint> {
    this.#size ??= (async () => {
      const meta = await this.#bucket.head(this.key);
      if (!meta) throw new NotInStore(this.key);
      return BigInt(meta.size);
    })();
    return this.#size;
  }

  /** Bytes [offset, offset + size) of the object. */
  async read(offset: bigint, size: bigint): Promise<Uint8Array> {
    if (size === 0n) return new Uint8Array(0);
    const total = await this.size();
    if (offset < 0n || offset + size > total) throw new Error(`${this.key}: bytes ${offset}+${size} are past its end (${total})`);
    const body = await this.#bucket.get(this.key, { range: { offset: Number(offset), length: Number(size) } });
    if (!body) throw new NotInStore(this.key);
    const bytes = new Uint8Array(await body.arrayBuffer());
    if (bytes.length !== Number(size)) throw new Error(`${this.key}: asked ${size} bytes at ${offset}, got ${bytes.length}`);
    this.requests += 1;
    this.bytes += bytes.length;
    return bytes;
  }
}

/** The object is not in the store. */
export class NotInStore extends Error {
  constructor(key: string) {
    super(`${key}: not in the store`);
  }
}
