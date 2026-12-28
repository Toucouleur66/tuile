<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<!-- Copyright (c) lapoule.dev -->

# tuile-catalogue

A catalogue of map sources, as **data**: what a source gives (imagery, a
map, an overlay, terrain), how it is read, who it belongs to and what its
licence permits. The engine knows readers, named by the standard they
implement; it knows no provider. Which providers exist is the business of
the catalogue a host loads — a file, or, as the usual case, a document
served at a URL by a dataset server and changed while clients run.

This crate is the schema, its validation and a loader that revalidates the
document. It does no I/O of its own: the document's bytes come through
[`feed::DocumentFetcher`], which the host implements over its transport.
It builds for `wasm32-unknown-unknown`, and a server validates what it
writes with the same functions a client validates what it reads.

## How a source is read: three levels, in this order

1. **A generic reader, named by its standard.** A source that a tile
   template (`tile-template`), a terrain's `layer.json`
   (`quantized-mesh`) or any other generic reader can express uses it.
2. **The asset service's generic path** (`asset-service`): an asset
   hosted and served in a standard form by the asset-service connector,
   named by its number.
3. **A connector of its own** (`connector`), only for a source that needs
   an implementation neither of the two can express — a session,
   addressing and metadata particular to one service.

Validation holds an entry to this order: an entry that asks for the asset
service or a connector while giving a generic reader's fields (a template,
a URL) is refused.

## The document

JSON, or TOML for a file; one schema. `schema_version` is `1`; a document
of another version is refused whole. Every other refusal is an entry's: an
invalid entry is refused by its id and the field at fault, and the rest
loads.

```toml
schema_version = 1
version = "2026-12-20.1"          # the server's own label, optional

[[source]]
id = "example.aerial"             # stable, lower case, [a-z0-9._-]
name = "Example aerial imagery"
kind = "imagery"                  # imagery | map | overlay | terrain
reader = "tile-template"
template = "https://{s}.tiles.example.org/aerial/{z}/{x}/{y}.jpeg"
subdomains = ["a", "b"]
crs = 3857                        # 3857 (web-mercator) or 4326 (geographic)
tile_size = 256
zoom = [0, 19]
bbox = [5.0, 45.0, 11.0, 48.0]    # west, south, east, north, degrees
licence = "CC-BY-4.0"             # SPDX where one exists
attribution = "© Example survey"
permissions = { may_store = "yes", may_derive = "yes", may_mix = "yes" }
docs = "https://example.org/aerial"

[source.credential]               # a NAME, resolved by the host; never a value
name = "EXAMPLE_TILES_KEY"
header = "Authorization"          # where it goes; never in the URL
```

The whole schema, field by field, is [`entry`]'s documentation, and
`example-catalogue.toml` beside this file is a catalogue of example
entries that loads.

### A terrain's grid

A terrain whose tiles are made from grids of heights (one read from
elevation image tiles) lays a regular grid of vertices on each tile and
says how many steps its sides take, by level, in `tile_steps`:

```toml
tile_steps = 128                                    # every level
tile_steps = { steps = 152, sample_spacing_m = 0.5 }
tile_steps = { steps = 76, levels = [{ from = 15, to = 18, steps = 128 }] }
```

Unstated, 76 steps (77 vertices) a side. With `sample_spacing_m`, a level
whose tile is `W` metres from south to north takes `min(steps, ⌊W /
spacing⌋)`: no vertex finer than a sample. A denser grid is drawn finer
and costs more: the graphics budget counts each tile at its grid's cost
before it lands. A quantized-mesh terrain (`quantized-mesh`, the asset
service's, a connector's) is served with its own vertices and never
resampled: it declares no `tile_steps`, and an entry that does is refused.

### Fields a server adds

`revision` (an entry's own revision label), `retired_at` (an instant
after which the server withdraws it) and a `[source.store]` table (how the
server holds the tiles, opaque to a client) are accepted and kept, so a
server can emit them without a new schema version.

## Revalidation

[`feed::Feed`] holds the catalogue a URL served and asks again with the
validator the server gave (`ETag`, `Last-Modified`). The answer is
`Unchanged`, or the entries added, changed and removed by id. Whatever
goes wrong on the way — a fetch, a document refused whole — the catalogue
held stays as it was. Every catalogue carries its
[`Revision`](document::Revision): the server's label and a digest of the
bytes.
