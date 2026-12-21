// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

use serde_json::json;
use tuile_catalogue::Catalogue;

use super::*;

const BASE: &str = "https://data.example.test";

const DOCUMENT: &str = r#"schema_version = 1

[[source]]
id = "aerial"
name = "Aerial"
kind = "imagery"
reader = "tile-template"
template = "https://hidden.example.test/{z}/{x}/{y}.jpeg"
crs = 3857
zoom = [0, 19]
bbox = [5.0, 45.0, 11.0, 48.0]
licence = "CC-BY-4.0"
attribution = "Example survey"

[source.accuracy]
gsd = 0.1
documented_by = "https://example.test/aerial/accuracy"

[source.capture]
datetime = "2023-06-14T10:38:23Z"
grain = "scene"
documented_by = "https://example.test/aerial/scenes"

[[source]]
id = "world"
name = "World map"
kind = "map"
reader = "tile-template"
template = "https://hidden.example.test/world/{z}/{x}/{y}.png"
crs = 4326
bbox = [170.0, -10.0, -170.0, 10.0]
licence = "ODbL-1.0"
attribution = "Example map"

[[source]]
id = "relief"
name = "Relief"
kind = "terrain"
reader = "quantized-mesh"
url = "https://hidden.example.test/relief/layer.json"
vertical_datum = "ellipsoid"
zoom = [0, 12]
licence = "CC-BY-4.0"
attribution = "Example relief"

[[source]]
id = "city"
name = "City"
kind = "tileset"
reader = "3d-tiles"
url = "https://hidden.example.test/city/tileset.json"
licence = "CC-BY-4.0"
attribution = "Example city"
"#;

fn source(id: &str) -> Source {
    let loaded = Catalogue::read(DOCUMENT.as_bytes()).expect("a document");
    assert_eq!(loaded.refusals, [], "the fixture reads whole");
    loaded.catalogue.get(id).expect("an entry").clone()
}

#[test]
fn a_collection_is_an_ogc_collection_and_a_stac_collection() {
    let c = collection(&source("aerial"), BASE);
    assert_eq!(c["id"], "aerial");
    assert_eq!(c["type"], "Collection");
    assert_eq!(c["stac_version"], "1.0.0");
    assert_eq!(c["license"], "CC-BY-4.0");
    assert_eq!(c["keywords"], json!(["imagery"]));
    assert_eq!(c["providers"], json!([{ "name": "Example survey" }]));
    assert_eq!(c["summaries"], json!({ "gsd": [0.1] }));
    assert_eq!(
        c["extent"],
        json!({
            "spatial": { "bbox": [[5.0, 45.0, 11.0, 48.0]] },
            "temporal": { "interval": [["2023-06-14T10:38:23Z", "2023-06-14T10:38:23Z"]] },
        })
    );
    let hrefs: Vec<&str> = c["links"]
        .as_array()
        .expect("links")
        .iter()
        .map(|l| l["href"].as_str().expect("href"))
        .collect();
    assert_eq!(
        hrefs,
        [
            "https://data.example.test/collections/aerial",
            "https://data.example.test/collections/aerial/tiles",
            "https://data.example.test/collections/aerial/tiles/tilejson.json",
        ]
    );
}

#[test]
fn an_entry_with_no_area_and_no_date_covers_the_world_at_no_time() {
    let c = collection(&source("relief"), BASE);
    assert_eq!(
        c["extent"]["spatial"]["bbox"],
        json!([[-180.0, -90.0, 180.0, 90.0]])
    );
    assert_eq!(c["extent"]["temporal"]["interval"], json!([[null, null]]));
    assert!(c.get("summaries").is_none());
}

#[test]
fn the_source_address_is_never_told() {
    for id in ["aerial", "world", "relief", "city"] {
        let s = source(id);
        let documents = [
            Some(collection(&s, BASE)),
            tilejson(&s, BASE),
            tilesets(&s, BASE),
            layer_json(&s, BASE),
        ];
        for document in documents.into_iter().flatten() {
            assert!(
                !document.to_string().contains("hidden.example.test"),
                "{id}"
            );
        }
    }
}

#[test]
fn tilejson_is_for_pictures_and_points_at_the_server() {
    let t = tilejson(&source("aerial"), BASE).expect("tilejson");
    assert_eq!(
        t,
        json!({
            "tilejson": "3.0.0",
            "name": "Aerial",
            "attribution": "Example survey",
            "scheme": "xyz",
            "tiles": ["https://data.example.test/collections/aerial/tiles/WebMercatorQuad/{z}/{y}/{x}"],
            "bounds": [5.0, 45.0, 11.0, 48.0],
            "minzoom": 0,
            "maxzoom": 19,
        })
    );
    assert!(tilejson(&source("relief"), BASE).is_none());
    assert!(tilejson(&source("city"), BASE).is_none());
}

#[test]
fn bounds_that_cross_the_antimeridian_are_widened_for_tilejson_and_kept_for_the_extent() {
    let s = source("world");
    assert_eq!(
        tilejson(&s, BASE).expect("tilejson")["bounds"],
        json!([-180.0, -10.0, 180.0, 10.0])
    );
    assert_eq!(
        collection(&s, BASE)["extent"]["spatial"]["bbox"],
        json!([[170.0, -10.0, -170.0, 10.0]])
    );
}

#[test]
fn tilesets_name_the_grid_the_entry_is_cut_on() {
    let mercator = tilesets(&source("aerial"), BASE).expect("tilesets");
    let one = &mercator["tilesets"][0];
    assert_eq!(
        one["tileMatrixSetURI"],
        "http://www.opengis.net/def/tilematrixset/OGC/WebMercatorQuad"
    );
    assert_eq!(one["crs"], "http://www.opengis.net/def/crs/EPSG/0/3857");
    assert_eq!(one["dataType"], "map");
    assert_eq!(
        one["links"][1]["href"],
        "https://data.example.test/collections/aerial/tiles/WebMercatorQuad/{tileMatrix}/{tileRow}/{tileCol}"
    );
    assert_eq!(one["links"][1]["templated"], true);

    let geographic = tilesets(&source("world"), BASE).expect("tilesets");
    assert_eq!(
        geographic["tilesets"][0]["crs"],
        "http://www.opengis.net/def/crs/OGC/1.3/CRS84"
    );
    assert_eq!(
        tilesets(&source("relief"), BASE).expect("tilesets")["tilesets"][0]["dataType"],
        "coverage"
    );
    assert!(tilesets(&source("city"), BASE).is_none());
}

#[test]
fn a_terrain_has_its_layer_json_and_no_other_entry_does() {
    let l = layer_json(&source("relief"), BASE).expect("layer.json");
    assert_eq!(
        l,
        json!({
            "tilejson": "2.1.0",
            "name": "Relief",
            "attribution": "Example relief",
            "format": "quantized-mesh-1.0",
            "scheme": "tms",
            "version": "1.0.0",
            "tiles": ["https://data.example.test/collections/relief/terrain/{z}/{x}/{y}.terrain"],
            "bounds": [-180.0, -90.0, 180.0, 90.0],
            "minzoom": 0,
            "maxzoom": 12,
        })
    );
    assert!(layer_json(&source("aerial"), BASE).is_none());
    let links = collection(&source("relief"), BASE)["links"].to_string();
    assert!(links.contains("/collections/relief/terrain/layer.json"));
}
