// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What an instrument is told.
//!
//! The render calls an [`Observer`] at three moments and takes nothing
//! back: an observer cannot change a film, only watch it being made.

use tuile_film::{FrameCamera, Mesh, TileKey};
use tuile_radiometry::Grade;

/// An imagery tile, the first time the render reads it.
pub struct ImageryIn<'a> {
    pub level: u8,
    pub x: u32,
    pub y: u32,
    /// As the store holds it: an encoded picture.
    pub bytes: &'a [u8],
    /// The store has renewed it since the pack was baked.
    pub renewed: bool,
    /// The grade its level is composed with.
    pub grade: Grade,
}

/// Where a tile's mesh and drape came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Built from the tile store, through the pack's references.
    Store,
    /// Carried by the pack.
    Pack,
}

/// A tile, as it enters the film.
pub struct TileIn<'a> {
    pub frame: u32,
    pub key: TileKey,
    pub origin: Origin,
    /// The imagery tiles of its drape, bottom first: level, x, y.
    pub imagery: &'a [(u8, u32, u32)],
    /// The terrain tile its mesh was built from — itself or an ancestor —
    /// when the pack says: level, x, y.
    pub terrain: Option<(u8, u32, u32)>,
    /// Its mesh, as the GPU is handed it.
    pub mesh: &'a Mesh,
}

/// Where time went, in milliseconds, step by step.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Timings {
    /// Reading terrain tiles from the store (cache or network).
    pub read_terrain: f64,
    /// Reading imagery tiles from the store.
    pub read_imagery: f64,
    /// Reading payloads from the pack.
    pub read_pack: f64,
    /// Terrain tiles made into meshes — on the render's thread, or the wait
    /// for those made ahead ([`Ahead`]).
    pub mesh: f64,
    /// Imagery decoded and laid on the terrain's spacing — on the render's
    /// thread, or the wait for what was decoded ahead.
    pub decode: f64,
    /// Textures written to the GPU.
    pub upload: f64,
    /// Drapes queued for composition, meshes entered.
    pub enter: f64,
    /// The frame's tiles stitched: the plan, and what it has the GPU hold
    /// anew.
    pub stitch: f64,
    /// The frame recorded and submitted.
    pub draw: f64,
    /// Waiting for the GPU and reading the picture back.
    pub readback: f64,
    /// Tiles let go.
    pub leave: f64,
    /// The observers.
    pub observe: f64,
    /// Handing the picture to the sink (for an encoder on its own thread:
    /// the wait for room, not the encoding).
    pub sink: f64,
    /// The frame's place in the pack: what enters, what leaves, its view.
    #[serde(default)]
    pub advance: f64,
    /// The host's light and overlays for the frame, and the sun's map they
    /// are made for.
    #[serde(default)]
    pub overlays: f64,
}

impl Timings {
    /// Every step, named, in the order a frame goes through them.
    pub fn steps(&self) -> [(&'static str, f64); 15] {
        [
            ("advance", self.advance),
            ("read terrain", self.read_terrain),
            ("read imagery", self.read_imagery),
            ("read pack", self.read_pack),
            ("build meshes", self.mesh),
            ("decode imagery", self.decode),
            ("upload textures", self.upload),
            ("enter tiles", self.enter),
            ("stitch tiles", self.stitch),
            ("overlays", self.overlays),
            ("record frame", self.draw),
            ("GPU + readback", self.readback),
            ("leave tiles", self.leave),
            ("observers", self.observe),
            ("sink", self.sink),
        ]
    }

    pub fn total(&self) -> f64 {
        self.steps().iter().map(|s| s.1).sum()
    }

    pub fn add(&mut self, other: &Timings) {
        self.read_terrain += other.read_terrain;
        self.read_imagery += other.read_imagery;
        self.read_pack += other.read_pack;
        self.mesh += other.mesh;
        self.decode += other.decode;
        self.upload += other.upload;
        self.enter += other.enter;
        self.stitch += other.stitch;
        self.draw += other.draw;
        self.readback += other.readback;
        self.leave += other.leave;
        self.observe += other.observe;
        self.sink += other.sink;
        self.advance += other.advance;
        self.overlays += other.overlays;
    }
}

/// What a frame took from the store's side, counted in meshes and imagery
/// tiles: what was built ahead — off the render's thread, from the plan —
/// and was ready when the frame needed it, or was waited for; and what
/// the render built on its own thread when it needed it. `early` is how
/// many of those built ahead were started during an earlier frame.
///
/// And what tunes [`crate::ReadAhead`]: how many times the reading ahead
/// stopped with something left to start because what was made and not
/// taken filled its bytes (`full`), and the most bytes that were waiting
/// to be taken (`most_waiting`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ahead {
    pub ready: usize,
    pub waited: usize,
    pub here: usize,
    pub early: usize,
    pub full: usize,
    pub most_waiting: u64,
}

impl Ahead {
    pub fn add(&mut self, other: &Ahead) {
        self.ready += other.ready;
        self.waited += other.waited;
        self.here += other.here;
        self.early += other.early;
        self.full += other.full;
        self.most_waiting = self.most_waiting.max(other.most_waiting);
    }
}

/// A picture, as it leaves.
pub struct FrameOut<'a> {
    /// The frame's number in the film.
    pub frame: u32,
    /// Its place among the frames rendered, from 0.
    pub index: u32,
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGBA8, sRGB-encoded: what a viewer sees — when an
    /// observer asked for it ([`Observer::wants_picture`]).
    pub rgba: Option<&'a [u8]>,
    /// Tiles drawn, and how many of them entered with this frame.
    pub tiles: usize,
    pub entered: usize,
    /// Drape layers drawn, by imagery level.
    pub layers: &'a [(u8, u32)],
    /// The tiles drawn, and the camera they were drawn for.
    pub selection: &'a [TileKey],
    pub camera: &'a FrameCamera,
    /// Up to the picture's readback: what follows has not happened yet.
    pub timings: Timings,
    /// The meshes and imagery tiles its entering tiles took, built ahead
    /// or not.
    pub ahead: Ahead,
    /// The picture's light as its pixels average it, before the lens's
    /// glare, the exposure and the grade — RGBA, 32-bit floats, row after
    /// row, in the renderer's units — when an observer asked for it
    /// ([`Observer::wants_light`]) and the frame has one eye.
    pub linear: Option<&'a [f32]>,
    /// The physical atmosphere the frame was lit by, when it has one.
    pub sky: Option<SkyOut<'a>>,
}

/// The physical atmosphere a frame was lit by: its uniform as the frame's
/// eye has it — where the sun and the Moon are, how large their discs are
/// drawn, what one unit of the model's radiance is in the renderer's — and
/// the model whose tables it read.
#[derive(Clone, Copy)]
pub struct SkyOut<'a> {
    pub uniform: &'a tuile_atmosphere::gpu::AtmosphereUniform,
    pub model: &'a tuile_atmosphere::LutAtmosphere,
}

/// An instrument on a render. Every method does nothing unless overridden.
pub trait Observer {
    fn imagery(&mut self, _tile: &ImageryIn<'_>) {}
    fn tile(&mut self, _tile: &TileIn<'_>) {}
    fn frame(&mut self, _frame: &FrameOut<'_>) {}
    /// Whether it reads a frame's light ([`FrameOut::linear`]): read back
    /// only when an observer does.
    fn wants_light(&self) -> bool {
        false
    }
    /// Whether it reads a frame's picture ([`FrameOut::rgba`]): read back
    /// only when an observer, or the sink, does.
    fn wants_picture(&self) -> bool {
        false
    }
}

/// Watches nothing.
impl Observer for () {}

/// Several instruments on one render, each told in turn.
impl Observer for Vec<Box<dyn Observer>> {
    fn imagery(&mut self, tile: &ImageryIn<'_>) {
        self.iter_mut().for_each(|o| o.imagery(tile));
    }
    fn tile(&mut self, tile: &TileIn<'_>) {
        self.iter_mut().for_each(|o| o.tile(tile));
    }
    fn frame(&mut self, frame: &FrameOut<'_>) {
        self.iter_mut().for_each(|o| o.frame(frame));
    }
    fn wants_light(&self) -> bool {
        self.iter().any(|o| o.wants_light())
    }
    fn wants_picture(&self) -> bool {
        self.iter().any(|o| o.wants_picture())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame's steps are fifteen, its place in the pack first and the
    /// host's overlays before the frame is recorded, and they add up.
    #[test]
    fn a_frames_steps_are_fifteen_and_add_up() {
        let t = Timings {
            advance: 1.0,
            overlays: 2.0,
            draw: 3.0,
            ..Timings::default()
        };
        assert_eq!(t.total(), 6.0);
        let mut sum = Timings::default();
        sum.add(&t);
        sum.add(&t);
        assert_eq!((sum.advance, sum.overlays, sum.draw), (2.0, 4.0, 6.0));
        let steps = t.steps();
        assert_eq!(steps.len(), 15);
        assert_eq!(steps[0], ("advance", 1.0));
        assert_eq!(steps[9], ("overlays", 2.0));
        assert_eq!(steps[10], ("record frame", 3.0));
    }

    /// Timings written before a frame's place and its overlays were timed
    /// read with those at zero.
    #[test]
    fn timings_from_before_the_advance_and_the_overlays_read_with_them_at_zero() {
        let older = r#"{"read_terrain": 1.0, "read_imagery": 0.0, "read_pack": 0.0,
            "mesh": 0.0, "decode": 0.0, "upload": 0.0, "enter": 0.0, "stitch": 0.0,
            "draw": 2.0, "readback": 0.0, "leave": 0.0, "observe": 0.0, "sink": 0.0}"#;
        let t: Timings = serde_json::from_str(older).expect("older timings");
        assert_eq!((t.read_terrain, t.draw), (1.0, 2.0));
        assert_eq!((t.advance, t.overlays), (0.0, 0.0));
    }
}
