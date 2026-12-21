// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! An entry, rendered in the shapes the standards give it: pure functions
//! from an entry and the base URL the server is reached at, to a JSON value.
//!
//! - [`collection`]: an OGC API collection that is also a STAC collection
//!   (the one document answers both: STAC's is a superset of the OGC one's
//!   fields it needs);
//! - [`tilejson`]: TileJSON 3.0, for the entries drawn as pictures;
//! - [`tilesets`]: the list of tilesets of OGC API - Tiles;
//! - [`layer_json`]: the `layer.json` of a quantized-mesh terrain (TileJSON
//!   2.1 with the terrain format: a de facto format, not an OGC one).
//!
//! The URLs in a document are the server's own (`base`), never the source's:
//! a client that reads the document is sent to the server, and the source's
//! address, which may name a host the server alone reaches, is not told.

use serde_json::{json, Map, Value};
use tuile_catalogue::entry::{Bbox, Grid, Kind, Reader};
use tuile_catalogue::time::format_instant;
use tuile_catalogue::Source;

const WEB_MERCATOR_QUAD: &str = "WebMercatorQuad";
const WORLD_CRS84_QUAD: &str = "WorldCRS84Quad";
const TMS_URI: &str = "http://www.opengis.net/def/tilematrixset/OGC";
const CRS_URI: &str = "http://www.opengis.net/def/crs";

/// The whole Earth, as a bounding box: what an entry that gives no area
/// covers.
const WORLD: [f64; 4] = [-180.0, -90.0, 180.0, 90.0];

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Imagery => "imagery",
        Kind::Map => "map",
        Kind::Overlay => "overlay",
        Kind::Terrain => "terrain",
        Kind::Tileset => "tileset",
        Kind::Footprints => "footprints",
    }
}

/// The tile matrix set an entry's tiles are cut on, and the CRS it is in.
/// `None` for an entry that is not served as tiles of a grid.
fn grid(source: &Source) -> Option<(&'static str, &'static str)> {
    match &source.reader {
        Reader::TileTemplate(t) => match t.grid {
            Grid::Geographic => Some((WORLD_CRS84_QUAD, "OGC/1.3/CRS84")),
            Grid::WebMercator => Some((WEB_MERCATOR_QUAD, "EPSG/0/3857")),
            Grid::Projected(_) => None,
        },
        Reader::QuantizedMesh { .. } => Some((WORLD_CRS84_QUAD, "OGC/1.3/CRS84")),
        _ => None,
    }
}

fn bbox_of(source: &Source) -> [f64; 4] {
    source
        .coverage
        .bbox
        .map_or(WORLD, |b: Bbox| [b.west, b.south, b.east, b.north])
}

/// A bounding box TileJSON can hold: one that crosses the antimeridian is
/// widened to the whole span, since the format's bounds are west to east.
fn tilejson_bounds(source: &Source) -> [f64; 4] {
    let [west, south, east, north] = bbox_of(source);
    if west > east {
        [-180.0, south, 180.0, north]
    } else {
        [west, south, east, north]
    }
}

fn temporal(source: &Source) -> Value {
    match source.capture.as_ref().and_then(|c| c.when) {
        Some(when) => json!([[format_instant(when.start), format_instant(when.end)]]),
        None => json!([[null, null]]),
    }
}

fn link(rel: &str, title: &str, href: String, kind: &str) -> Value {
    json!({ "rel": rel, "title": title, "href": href, "type": kind })
}

fn links(source: &Source, base: &str) -> Vec<Value> {
    let id = &source.id;
    let mut links = vec![link(
        "self",
        "This dataset",
        format!("{base}/collections/{id}"),
        "application/json",
    )];
    if grid(source).is_some() {
        links.push(link(
            "http://www.opengis.net/def/rel/ogc/1.0/tilesets-map",
            "Tilesets",
            format!("{base}/collections/{id}/tiles"),
            "application/json",
        ));
    }
    if source.kind.is_raster() && grid(source).is_some() {
        links.push(link(
            "describedby",
            "TileJSON",
            format!("{base}/collections/{id}/tiles/tilejson.json"),
            "application/json",
        ));
    }
    if matches!(source.reader, Reader::QuantizedMesh { .. }) {
        links.push(link(
            "describedby",
            "layer.json",
            format!("{base}/collections/{id}/terrain/layer.json"),
            "application/json",
        ));
    }
    links
}

/// The entry as an OGC API collection that is also a STAC collection.
pub fn collection(source: &Source, base: &str) -> Value {
    let mut out = Map::new();
    out.insert("id".into(), json!(source.id));
    out.insert("title".into(), json!(source.name));
    out.insert(
        "description".into(),
        json!(format!("{}, {}", source.name, kind_name(source.kind))),
    );
    out.insert("type".into(), json!("Collection"));
    out.insert("stac_version".into(), json!("1.0.0"));
    out.insert("license".into(), json!(source.licence));
    out.insert("keywords".into(), json!([kind_name(source.kind)]));
    out.insert("providers".into(), json!([{ "name": source.attribution }]));
    out.insert(
        "extent".into(),
        json!({
            "spatial": { "bbox": [bbox_of(source)] },
            "temporal": { "interval": temporal(source) },
        }),
    );
    if let Some(gsd) = source.accuracy.as_ref().and_then(|a| a.gsd_m) {
        out.insert("summaries".into(), json!({ "gsd": [gsd] }));
    }
    out.insert("links".into(), Value::Array(links(source, base)));
    Value::Object(out)
}

/// The entry as TileJSON 3.0; `None` for one that is not drawn as pictures.
pub fn tilejson(source: &Source, base: &str) -> Option<Value> {
    if !source.kind.is_raster() {
        return None;
    }
    let (tms, _) = grid(source)?;
    let mut out = Map::new();
    out.insert("tilejson".into(), json!("3.0.0"));
    out.insert("name".into(), json!(source.name));
    out.insert("attribution".into(), json!(source.attribution));
    out.insert("scheme".into(), json!("xyz"));
    out.insert(
        "tiles".into(),
        json!([format!(
            "{base}/collections/{}/tiles/{tms}/{{z}}/{{y}}/{{x}}",
            source.id
        )]),
    );
    out.insert("bounds".into(), json!(tilejson_bounds(source)));
    if let Some((min, max)) = source.coverage.zoom {
        out.insert("minzoom".into(), json!(min));
        out.insert("maxzoom".into(), json!(max));
    }
    Some(Value::Object(out))
}

/// The entry's list of tilesets, as OGC API - Tiles gives it; `None` for one
/// that has no tiles of a grid.
pub fn tilesets(source: &Source, base: &str) -> Option<Value> {
    let (tms, crs) = grid(source)?;
    let data_type = if source.kind == Kind::Terrain {
        "coverage"
    } else {
        "map"
    };
    let tiles = format!(
        "{base}/collections/{}/tiles/{tms}/{{tileMatrix}}/{{tileRow}}/{{tileCol}}",
        source.id
    );
    Some(json!({
        "tilesets": [{
            "title": source.name,
            "dataType": data_type,
            "tileMatrixSetURI": format!("{TMS_URI}/{tms}"),
            "crs": format!("{CRS_URI}/{crs}"),
            "links": [
                link("self", "This tileset", format!("{base}/collections/{}/tiles/{tms}", source.id), "application/json"),
                { "rel": "item", "title": "A tile", "href": tiles, "templated": true },
            ],
        }]
    }))
}

/// The `layer.json` of a quantized-mesh terrain; `None` for any other entry.
pub fn layer_json(source: &Source, base: &str) -> Option<Value> {
    if !matches!(source.reader, Reader::QuantizedMesh { .. }) {
        return None;
    }
    let mut out = Map::new();
    out.insert("tilejson".into(), json!("2.1.0"));
    out.insert("name".into(), json!(source.name));
    out.insert("attribution".into(), json!(source.attribution));
    out.insert("format".into(), json!("quantized-mesh-1.0"));
    out.insert("scheme".into(), json!("tms"));
    out.insert("version".into(), json!("1.0.0"));
    out.insert(
        "tiles".into(),
        json!([format!(
            "{base}/collections/{}/terrain/{{z}}/{{x}}/{{y}}.terrain",
            source.id
        )]),
    );
    out.insert("bounds".into(), json!(tilejson_bounds(source)));
    if let Some((min, max)) = source.coverage.zoom {
        out.insert("minzoom".into(), json!(min));
        out.insert("maxzoom".into(), json!(max));
    }
    Some(Value::Object(out))
}

#[cfg(test)]
mod tests;
