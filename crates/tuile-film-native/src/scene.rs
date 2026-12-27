// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A film given as a scene file, made ready for the stages every film goes
//! through: the file read ([`read`]), and the bake set out on it
//! ([`set_out`]) — its sources, its camera held over the relief those
//! sources have, a camera a frame. What the frames show is
//! [`tuile_film::scene`]'s.

use std::path::Path;

use tuile_bake::open::Ground;
use tuile_bake::tape::TapeBake;
use tuile_film::{BakedView, SceneFilm};
use tuile_scene::Notation;

use crate::engine::asset_of;
use crate::Error;

/// The scene file at `path`, as a film at `fps` pictures a second. Refused
/// at the node a film cannot show.
pub fn read(path: &Path, fps: f64) -> Result<SceneFilm, Error> {
    let named = path.display();
    let notation = Notation::of_file(path)
        .ok_or_else(|| format!("{named}: a scene is a .yaml, .yml or .json file"))?;
    let text = std::fs::read_to_string(path).map_err(|e| format!("{named}: {e}"))?;
    let document = match notation {
        Notation::Json => tuile_scene::from_json(&text),
        Notation::Yaml => tuile_scene::from_yaml(&text),
    }
    .map_err(|e| format!("{named}: {e}"))?;
    SceneFilm::of(&document, fps).map_err(|e| format!("{named}: {e}").into())
}

/// Sets `bake` to bake `film`: the relief and the imagery the scene names,
/// where the bake does not name others; then the scene's camera, held over
/// that relief ([`TapeBake::relief`]), a frame a pose. Returns the film
/// over its ground.
pub async fn set_out(film: SceneFilm, bake: &mut TapeBake) -> Result<SceneFilm, Error> {
    let sources = film.sources();
    let stated = [&sources.terrain, &sources.imagery];
    if bake.ground != Ground::Ion && stated.iter().any(|source| source.is_some()) {
        return Err("the scene names its ground's sources, and the film is asked another".into());
    }
    let [terrain, imagery] = stated.map(|source| source.as_ref().map(asset_of).transpose());
    bake.terrain = bake.terrain.or(terrain?);
    bake.imagery = bake.imagery.or(imagery?);
    let film = match film.ground_wanted() {
        Some(wanted) => {
            let heights = bake.relief(wanted.level, &wanted.places).await?;
            film.over_ground(&heights)?
        }
        None => film,
    };
    let viewport = [bake.viewport.0, bake.viewport.1];
    bake.poses = film.views(viewport)?.iter().map(posed).collect();
    Ok(film)
}

fn posed(view: &BakedView) -> tuile_tape::Frame {
    tuile_tape::Frame {
        position: view.position,
        direction: view.direction,
        up: view.up,
        fovy: view.fovy_rad,
    }
}
