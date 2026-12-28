// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A bake wherever there is something to run a future.
//!
//! [`bake_over`] is a whole bake as one future: the geometry server and the
//! driver, polled side by side, over sources the host opened. It starts no
//! thread, reads neither a clock nor the environment and opens no file: the
//! host lends it all of that ([`Host`]). A page runs it in a worker; the
//! tests run it natively too, to hold the two to the same pack.
//!
//! The pack it makes refers to its source tiles and holds none of them
//! ([`tuile_pack::Content::References`]): it is a few megabytes, returned as
//! bytes, and nothing of it needs a disk while it is made.

use std::future::Future;
use std::ops::Range;
use std::pin::Pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use async_trait::async_trait;
use tuile_core::budget::BudgetConfig;
use tuile_core::offload::Offload;
use tuile_core::runtime::{Breather, Clock, GeometryServer, Pause};
use tuile_core::traversal::{Config, ViewStateParams};
use tuile_pack::{NoPayload, PackWriter};
use tuile_planetary::{globe_with_provenance, HeldDrape, NightImagery, Sources};

use crate::assembly::{imagery_of, terrain_of, Cache, Making, NoImagery};
use crate::drawer::GroundDrawer;
use crate::driver::{self, Crew, Shots};
use crate::engine::{Engine, Means, SessionConfig};
use crate::settings::Tuning;
use crate::stages::{Order, PackContent, PackedMirror, SceneName, Took, FRAMES_AHEAD};
use crate::tile::{Finish, Frame, FrameError, TextureMemo};
use crate::watch::{Silent, Watch};
use crate::Cancel;

/// What the host lends a bake.
#[derive(Clone)]
pub struct Host {
    /// Who does the CPU's work: decoding, and making frames ready.
    pub work: Arc<dyn Offload>,
    /// The session's time, for its loads' timeouts and retries.
    pub clock: Clock,
    /// Done after so long: what bounds a frame's time.
    pub after: Arc<dyn Fn(Duration) -> Pause + Send + Sync>,
    /// What the server yields through every so many tiles, where its host's
    /// messages come in only while nothing runs; none never yields.
    pub breather: Option<(usize, Breather)>,
}

/// The ground a film is baked over.
pub struct Over {
    /// Asked for the assets below, once.
    pub sources: Arc<dyn Sources>,
    pub terrain: i64,
    pub imagery: Option<i64>,
    /// The night layer above the imagery, when there is one.
    pub night: Option<NightImagery>,
    /// Where source tiles are kept, when they are.
    pub cache: Option<Arc<dyn tuile_core::storage::ContentStore>>,
}

/// The film baked: its cameras, and everything that decides its frames.
pub struct Film {
    /// The film's cameras: frame `n` is the `n - 1`th.
    pub poses: Vec<tuile_tape::Frame>,
    /// The sun of each, for a film with shadows; empty for one without.
    pub suns: Vec<glam::DVec3>,
    /// The frames of this pack, both in it.
    pub frames: (u32, u32),
    pub viewport: (f64, f64),
    pub scene: SceneName,
    pub culling: String,
    /// The layers of the tile store the pack's references name.
    pub content: PackContent,
    pub traversal: Config,
    /// What a machine would have changed, stated: nothing here reads an
    /// environment.
    pub tuning: Tuning,
    /// How deep the quadtree may divide; none is as deep as the imagery.
    pub max_level: Option<u32>,
    /// The largest side a tile's mosaic is composed at.
    pub bake_max_size: u32,
    /// The terrain's allowance above its ancestors' ranges
    /// ([`tuile_planetary::GlobeOptions::terrain_errors_allowed`]).
    pub terrain_errors_allowed: f64,
    /// What is kept, in bytes, of what frames leave behind them.
    pub release_beyond: Option<u64>,
    pub cancel: Cancel,
}

/// A pack made in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packed {
    pub scene: String,
    /// What each frame converged on, the first frame's first.
    pub selections: Vec<u64>,
    pub bytes: Vec<u8>,
}

/// Bakes `film` over `over` into a pack by reference.
pub async fn bake_over(film: Film, over: Over, host: Host) -> Result<Packed, String> {
    let packed = PackedMirror::new();
    let (engine, server) = opened(&film, over, &host, packed.held_drape()).await?;
    let order = film.order(packed);
    let mut shots = Given { film, engine, host };
    let crew = Crew {
        work: Arc::clone(&shots.host.work),
        watch: Arc::new(Silent),
    };
    let open = |scene, origin| Ok(PackWriter::with_spill(scene, origin, Box::new(NoPayload)));
    let baked = beside(
        server,
        Box::pin(driver::bake(&mut shots, order, open, crew)),
    )
    .await?;
    let mut bytes = Vec::new();
    baked
        .writer
        .finish_into(&mut bytes)
        .map_err(|e| format!("finishing the pack: {e}"))?;
    Ok(Packed {
        scene: baked.scene,
        selections: baked.selections,
        bytes,
    })
}

/// `front`'s value, `other` polled beside it and let go with it.
async fn beside<T>(mut other: Running, mut front: Pin<Box<impl Future<Output = T>>>) -> T {
    let mut ended = false;
    std::future::poll_fn(|cx| {
        if let Poll::Ready(value) = front.as_mut().poll(cx) {
            return Poll::Ready(value);
        }
        if !ended {
            ended = other.as_mut().poll(cx).is_ready();
        }
        Poll::Pending
    })
    .await
}

/// The geometry server's loop, on the heap: its state is
/// large, and wasm's stack is a megabyte.
type Running = Pin<Box<dyn Future<Output = ()>>>;

/// `server`'s loop, on what `host` lends it. A function of its own, never a
/// part of the bake's future: the server is moved here by value, and those
/// copies leave the stack before anything is baked.
fn running(server: Box<GeometryServer>, host: &Host) -> Running {
    let server = server.with_clock(Arc::clone(&host.clock));
    let server = match &host.breather {
        Some((every, pause)) => server.with_breather(*every, Arc::clone(pause)),
        None => server,
    };
    Box::pin(server.run())
}

/// The engine over `over`, and the server it converges on.
async fn opened(
    film: &Film,
    over: Over,
    host: &Host,
    held: HeldDrape,
) -> Result<(Engine, Running), String> {
    let making = Making {
        max_level: film.max_level,
        held_drape: Some(held),
        composed_at: film.bake_max_size,
        finish: Finish::Identity,
        terrain_errors_allowed: film.terrain_errors_allowed,
    };
    let cache = || -> Cache { over.cache.clone() };
    let (layer, terrain) = terrain_of(&*over.sources, over.terrain, cache()).await?;
    let work = Arc::clone(&host.work);
    let (tree, loader, heights, provenance) = match over.imagery {
        None => globe_with_provenance(terrain, NoImagery, layer, making.bare(), work),
        Some(asset) => {
            let imagery = imagery_of(&*over.sources, asset, cache()).await?;
            let options = making.draped(None, over.night.clone());
            globe_with_provenance(terrain, imagery, layer, options, work)
        }
    };
    let means = Means {
        // A bake that names its tiles encodes no texture and draws no ground.
        textures: Arc::new(TextureMemo::new(0)),
        drawer: GroundDrawer::with_parked_budget(0),
        work: Arc::clone(&host.work),
        watch: Arc::new(Silent) as Arc<dyn Watch>,
    };
    let config = film.session();
    let traversal = film.tuning.traversal(config.traversal.clone());
    let budget = film.tuning.budget(config.budget.clone());
    let (mut engine, server) =
        Engine::open(tree, loader, config, traversal, budget, means).map_err(|e| e.to_string())?;
    engine.heights = Some(heights);
    engine.provenance = Some(provenance);
    Ok((engine, running(server, host)))
}

impl Film {
    fn session(&self) -> SessionConfig {
        SessionConfig {
            traversal: self.traversal.clone(),
            budget: BudgetConfig::batch(),
            finish: Finish::Identity,
            release_beyond: self.release_beyond,
            cancel: self.cancel.clone(),
            ..SessionConfig::exact(self.bake_max_size)
        }
    }

    fn order(&self, packed: PackedMirror) -> Order {
        Order {
            first: self.frames.0,
            last: self.frames.1,
            viewport: self.viewport,
            scene: self.scene.clone(),
            culling: self.culling.clone(),
            content: self.content.clone(),
            packed,
        }
    }

    fn pose(&self, number: u32) -> Option<tuile_tape::Frame> {
        self.poses.get(number.checked_sub(1)? as usize).copied()
    }
}

/// A film's frames, every camera known, on an engine of its own.
struct Given {
    film: Film,
    engine: Engine,
    host: Host,
}

#[async_trait(?Send)]
impl Shots for Given {
    async fn pose(&mut self, number: u32) -> Result<tuile_tape::Frame, String> {
        self.film
            .pose(number)
            .ok_or_else(|| format!("past the {} poses given", self.film.poses.len()))
    }

    fn ahead(&mut self, numbers: Range<u32>) -> Vec<tuile_tape::Frame> {
        numbers.filter_map(|n| self.film.pose(n)).collect()
    }

    fn sun(&mut self, number: u32) -> Option<glam::DVec3> {
        let index = number.checked_sub(1)? as usize;
        self.film.suns.get(index).copied()
    }

    fn frames_ahead(&self) -> usize {
        FRAMES_AHEAD
    }

    fn announce(&mut self, views: Vec<ViewStateParams>) -> Result<(), String> {
        self.engine.ahead(views).map_err(|e| e.to_string())
    }

    async fn converge(&mut self, views: Vec<ViewStateParams>) -> Result<Frame, String> {
        let within = self.engine.config.frame_timeout;
        let late = (self.host.after)(within);
        let frame = self.engine.frame(views);
        match futures_util::future::select(std::pin::pin!(frame), late).await {
            futures_util::future::Either::Left((frame, _)) => frame.map_err(|e| e.to_string()),
            futures_util::future::Either::Right(_) => Err(FrameError::TimedOut(within).to_string()),
        }
    }

    /// Never measured: nothing here reads a clock.
    fn took(&self) -> Took {
        Took::default()
    }
}
