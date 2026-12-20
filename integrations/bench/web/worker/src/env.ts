// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

// The worker's bindings, typed by the part of them it uses: the object store
// (read-only by use), the page's static files, and the access policy's values.

/** An object's metadata, as the store's `head` gives it. */
export interface StoredObject {
  size: number;
  httpEtag?: string;
}

/** An object's body, as the store's `get` gives it. */
export interface StoredBody extends StoredObject {
  arrayBuffer(): Promise<ArrayBuffer>;
}

export interface Listed {
  objects: { key: string; size: number }[];
  delimitedPrefixes: string[];
  truncated: boolean;
  cursor?: string;
}

/** The part of the object-store binding the worker uses: no write call. */
export interface Bucket {
  head(key: string): Promise<StoredObject | null>;
  get(key: string, options?: { range?: { offset: number; length: number } }): Promise<StoredBody | null>;
  list(options: { prefix: string; delimiter: string; cursor?: string; limit?: number }): Promise<Listed>;
}

export interface Env {
  BUCKET: Bucket;
  ASSETS: { fetch(request: Request): Promise<Response> };
  ACCESS_TEAM?: string;
  ACCESS_AUD?: string;
}
