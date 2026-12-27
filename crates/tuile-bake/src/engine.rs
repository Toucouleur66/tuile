// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! One session's engine: frames converged on the messages of a geometry
//! server, their tiles finished on whatever the shell lends.
//!
//! The core of a bake. It opens no file, starts no thread, reads neither a
//! clock nor the environment, and names no runtime: it is a future, woken by
//! the server's messages and by the tiles it had finished. The shell
//! ([`crate::Session`] on a machine) runs the server beside it, bounds a
//! frame's time, and lends the two things a frame costs — the work
//! ([`Offload`]) and somewhere to say how it goes ([`Watch`]).

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use futures_channel::oneshot;
use futures_util::future::LocalBoxFuture;
use futures_util::stream::FuturesUnordered;
use futures_util::{FutureExt, StreamExt};
use glam::DVec3;
use tuile_core::budget::{BudgetConfig, DrawItem, Generation, ResourceId, Role};
use tuile_core::content::{DecodedMesh, DecodedTileContent, DrapeContent};
use tuile_core::drive::SceneState;
use tuile_core::offload::Offload;
use tuile_core::protocol::{
    AheadView, ClientMessage, GeometryStream, InProcessStream, Reach, ResourceContent,
    ServerMessage, StreamError,
};
use tuile_core::runtime::{in_process_with, GeometryServer};
use tuile_core::source::{TileId, TileLoader, TileTree};
use tuile_core::traversal::{Config, ViewState, ViewStateParams};

use crate::drawer::{GroundDrawer, Selected, SelectedTile};
use crate::shed::{KeptTile, Shedding};
use crate::tile::{
    dress_for, finish_dressed_as, Finish, Frame, FrameError, TextureMemo, TileGeometry,
};
use crate::watch::{PumpStats, Resolved, Watch};
use crate::Cancel;

/// What a renderer must decide before the first frame.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub traversal: Config,
    /// The budget the session's geometry server runs on:
    /// [`BudgetConfig::batch`] — unbounded, exact, never cancelling what a
    /// frame needs. A frame is answered when the server says every mesh and
    /// drape it needs is held (`frame_ready`, I13); a load that takes longer
    /// than its `load_timeout` or fails ends the session with the reason
    /// (`FailurePolicy::EndSession`): a bake never ships a hole. The
    /// timeout is 120 s by default and the host's to set — here, or by
    /// `TUILE_LOAD_TIMEOUT_S` — to cover its client's retry envelope.
    /// [`crate::exact_budget`] applies the environment's knobs to it.
    pub budget: BudgetConfig,
    /// Longest a single frame may take to become ready.
    ///
    /// The outer bound, over the budget's per-load `load_timeout`: a frame
    /// of thousands of loads that each arrive in time can still take a
    /// long while, and a node that stopped must be told from one that is
    /// working. This turns a frame that never becomes ready into a
    /// reported failure.
    pub frame_timeout: Duration,
    /// Longest dropping the session waits, in all, for the work it started
    /// to stop: its geometry server to end — which aborts the loads still
    /// in flight — then its runtime's tasks. Default
    /// [`SessionConfig::TEARDOWN_TIMEOUT`].
    ///
    /// A bake whose frame failed drops its session to return the failure:
    /// a load that cannot be stopped (code that never yields, a blocking
    /// call) would otherwise hold that return for ever. Past this bound the
    /// session says how much it left running, and lets it go: what is left
    /// keeps running on its own threads until it ends or the process does.
    pub teardown_timeout: Duration,
    /// Whether a frame that converged but lost tiles along the way is an error.
    ///
    /// Default `true`, and it should stay true anywhere the output is kept. A
    /// failed tile does not leave a hole: its ancestor stands in, so the frame
    /// renders plausibly at the wrong level of detail. That is the worst kind of
    /// defect — invisible until someone compares two frames rendered on
    /// different machines.
    pub fail_on_tile_errors: bool,
    /// Names the data this session serves, and scopes every asset URI it hands
    /// out. See [`Frame::texture_uri`] for why it exists and why it is a name
    /// rather than a counter.
    ///
    /// It must be stable for the same sources and distinct for different ones.
    /// [`crate::Session::globe`] derives it from the ion asset ids; a host wiring its
    /// own sources chooses its own, and choosing badly means one session's
    /// textures answering another's requests.
    pub dataset: String,
    /// Largest side of the per-tile imagery mosaic baked before the boundary.
    ///
    /// Draped imagery crosses the ABI as one owned texture per tile
    /// ([`tuile_core::raster::bake_imagery`]) — a Hydra host authors one
    /// `UsdUVTexture` per tile and knows nothing about layers. This caps the
    /// bake; the bake itself picks the finest layer's scale below it.
    pub bake_max_size: u32,
    /// What each tile is finished into. See [`Finish`].
    pub finish: Finish,
    /// What the session keeps, in bytes, of what frames leave behind: once
    /// a frame is ready, everything the frame did not need is let go — both
    /// copies, the session's and the server's — down to this
    /// (`ClientMessage::ReleaseBeyond`, deterministic: the same flight lets
    /// go of the same resources). A frame never waits on less for it —
    /// nothing a frame needs is ever let go — so this bounds a long
    /// flight's memory, never a frame's; what was let go is loaded again
    /// when a later frame needs it. `None` keeps everything.
    /// `TUILE_BAKE_KEEP_GIB` when the environment says.
    pub release_beyond: Option<u64>,
    /// The host's word that the work is no longer wanted ([`Cancel`]):
    /// looked at before every frame and listened to while one waits on its
    /// loads. Raised, every frame fails with [`FrameError::Cancelled`] and
    /// the session is good for nothing but being dropped. Never raised by
    /// default.
    pub cancel: Cancel,
    /// The fallback specification the session's geometry server runs under:
    /// which imagery layers' far tiles are draped from a substitute
    /// (`docs/explorations/imagery-layer-substitution.md`). None, the
    /// default, substitutes nothing; a rule names a substitute only where
    /// the globe was opened with one (`GlobeConfig::substitute`).
    /// Batch decides it from each frame alone: the near level of the frame.
    pub fallbacks: tuile_core::budget::FallbackSpec,
}

impl SessionConfig {
    /// [`SessionConfig::teardown_timeout`]'s default: ten seconds. A load
    /// that answers is aborted in microseconds once the server ends; this
    /// is for one that cannot be.
    pub const TEARDOWN_TIMEOUT: Duration = Duration::from_secs(10);

    /// The configuration of a bake, its mosaics no larger than
    /// `bake_max_size` a side, whatever the machine.
    pub fn exact(bake_max_size: u32) -> Self {
        Self {
            traversal: Config::default(),
            // Each load is bounded by the budget's `load_timeout` (120 s in
            // `BudgetConfig::batch`): a load that has not answered by then
            // ends the session, with the resource it was waiting on named
            // (`FailurePolicy::EndSession`). The store's patient retries
            // (`RetryConfig::patient`) run inside that bound.
            budget: BudgetConfig::batch(),
            // And the frame as a whole by this: thousands of loads that each
            // answer in time can still take a while, and a node that stopped
            // must be told from one that is working. Fifteen minutes: the
            // job is capped at 7200 s for 2880 frames, so one stuck frame
            // costs an eighth of the run and then *reports*, instead of
            // sitting in `wait` until the platform kills it with no reason
            // attached.
            frame_timeout: Duration::from_secs(900),
            teardown_timeout: Self::TEARDOWN_TIMEOUT,
            fail_on_tile_errors: true,
            // Deliberately not "" — an empty dataset would collapse the URI to
            // `tuile:///tile/...`, which resolves but scopes nothing.
            dataset: "default".into(),
            bake_max_size: bake_max_size.clamp(64, 8192),
            finish: Finish::Pictures,
            release_beyond: None,
            cancel: Cancel::new(),
            fallbacks: tuile_core::budget::FallbackSpec::none(),
        }
    }
}

/// What the shell lends an engine: what it keeps its textures and its ground
/// in, sized by whoever knows the machine, and who works for it.
pub(crate) struct Means {
    pub textures: Arc<TextureMemo>,
    pub drawer: GroundDrawer,
    pub work: Arc<dyn Offload>,
    pub watch: Arc<dyn Watch>,
}

/// A live session's engine: see the module.
pub(crate) struct Engine {
    pub(crate) stream: InProcessStream,
    pub(crate) config: SessionConfig,
    /// The ground's heights as the resident terrain gives them, when the
    /// source keeps them (a globe does). See [`crate::Session::heights`].
    pub(crate) heights: Option<Arc<tuile_terrain::TerrainHeights>>,
    /// What each tile is made from, when the source notes it (a globe does).
    pub(crate) provenance: Option<Arc<tuile_planetary::Provenance>>,
    /// Baked, encoded textures kept across frames. See [`TextureMemo`].
    textures: Arc<TextureMemo>,
    /// What the consumer holds of the stream: each mesh and drape as the
    /// server delivered it.
    ///
    /// The server sends a resource's `Content` **once per residency** and
    /// never again — the invariant the whole streaming protocol is built on.
    /// So what came is kept here, exactly as the interactive viewer keeps
    /// it: filled by `Content`, emptied by `Evict`, everything else survives.
    pub(crate) held: Held,
    /// Each drawn tile, finished from the mesh and the drapes it wears, with
    /// that dressing: a tile drawn again in the same dressing is not
    /// finished again.
    resident: HashMap<TileId, Finished>,
    /// The consumer's view of the selection, rebuilt from the server's
    /// messages and **kept across frames**.
    scene: SceneState,
    /// Monotone, one per frame. Echoed back on every `Select`, which is how a
    /// selection is known to answer the current camera rather than the
    /// previous one.
    generation: u64,
    /// What is kept of every resident tile's terrain, when the session is
    /// asked to keep it ([`crate::Session::keep_ground`]): what
    /// [`crate::Session::ground`] draws the ground from, whatever `finish` lets go.
    grounds: Option<Grounds>,
    /// The loader's side of a session that finishes by identity: its meshes
    /// shed as they load, the ground kept of each handed over by tile
    /// ([`crate::shed`]). `None` for a session that keeps its meshes.
    pub(crate) shedding: Option<Arc<Shedding>>,
    /// The ground last drawn, tile by tile, prepared and held for
    /// stitching: a tile selected again is not prepared again.
    drawer: GroundDrawer,
    /// Where tiles are finished.
    work: Arc<dyn Offload>,
    /// Whoever is told how it goes.
    watch: Arc<dyn Watch>,
}

impl Engine {
    /// An engine over a resolved tree and loader, on the `traversal` and
    /// `budget` it is given as they are, and the server it converges on: a
    /// future the caller runs, beside it, until the engine is dropped.
    pub(crate) fn open(
        tree: Box<dyn TileTree>,
        loader: Arc<dyn TileLoader>,
        config: SessionConfig,
        traversal: Config,
        budget: BudgetConfig,
        means: Means,
    ) -> std::io::Result<(Self, Box<GeometryServer>)> {
        // Every knob that can move a selection, once, at the top of the
        // stream. A run that differs because it was configured differently is
        // not the bug worth chasing, and this is what tells the two apart
        // before any time is spent.
        tuile_core::det!(
            "config",
            max_sse = traversal.maximum_screen_space_error,
            cull = traversal.cull,
            horizon = traversal.horizon_culling,
            uniform = traversal.uniform_detail,
            uniform_radius = traversal.uniform_detail_radius,
            forbid_holes = traversal.forbid_holes,
            policy = tuile_core::determinism::dbg(budget.policy),
            pinned_level = tuile_core::determinism::dbg(budget.pinned_level),
            imagery_cap = budget.imagery_cap(),
            max_drape_side = budget.max_drape_side,
            in_flight = tuile_core::determinism::dbg(budget.max_in_flight),
            local_reads = budget.max_local_reads,
            occluder = tree.occluder().map(|o| o.radius),
            bake_max = config.bake_max_size,
        );
        // Said once per session, because both halves of a cull can be right on
        // their own and still not be joined: the traversal can be told to cull
        // against an occluder the tree never offers, and the only symptom is a
        // selection that reaches the far side of the planet with nothing in
        // the logs to say why.
        tracing::info!(
            cull = traversal.cull,
            horizon_culling = traversal.horizon_culling,
            occluder = ?tree.occluder(),
            "traversal culling"
        );
        // A session that names its tiles holds none of their meshes: they
        // are shed as they load, and the ground it keeps handed over.
        let shedding = (config.finish == Finish::Identity)
            .then(|| Arc::new(Shedding::new(loader.clone(), Arc::clone(&means.work))));
        let loader: Arc<dyn TileLoader> = match &shedding {
            Some(shedding) => shedding.clone(),
            None => loader,
        };
        let (stream, server) = served(tree, loader, traversal, budget)?;
        // The fallback specification before the first frame, when there is
        // one: a session without sends nothing it did not send before.
        if !config.fallbacks.is_none() {
            stream
                .send(ClientMessage::Fallbacks(config.fallbacks.clone()))
                .map_err(|e| std::io::Error::other(e.to_string()))?;
        }

        let engine = Self {
            stream,
            config,
            heights: None,
            provenance: None,
            textures: means.textures,
            held: Held::default(),
            resident: HashMap::new(),
            scene: SceneState::default(),
            generation: 0,
            grounds: None,
            shedding,
            drawer: means.drawer,
            work: means.work,
            watch: means.watch,
        };
        Ok((engine, server))
    }

    /// See [`crate::Session::keep_ground`].
    pub(crate) fn keep_ground(&mut self) {
        self.grounds.get_or_insert_with(Grounds::default);
        if let Some(shedding) = &self.shedding {
            shedding.keep_ground(false);
        }
    }

    /// See [`crate::Session::keep_ground_and_meshes`].
    pub(crate) fn keep_ground_and_meshes(&mut self) {
        self.grounds
            .get_or_insert_with(Grounds::default)
            .as_it_came
            .get_or_insert_with(HashMap::new);
        if let Some(shedding) = &self.shedding {
            shedding.keep_ground(true);
        }
    }

    /// See [`crate::Session::ground_as_it_came`].
    pub(crate) fn ground_as_it_came(
        &self,
        how: tuile_film::ground::Prepare,
    ) -> Option<tuile_film::ground::Ground> {
        let grounds = self.grounds.as_ref()?;
        let meshes = grounds.as_it_came.as_ref()?;
        let mut stitching = tuile_film::stitching::Stitching::default();
        let mut keys = Vec::new();
        for tile in &drawn_tiles(&self.scene) {
            let (Some((origin, mesh)), true) = (meshes.get(tile), grounds.kept.contains_key(tile))
            else {
                continue;
            };
            let key = tuile_film::TileKey {
                id: tile.0,
                drape: 0,
            };
            let mesh = tuile_film::stitching::encoded(mesh, origin.to_array(), [1.0; 4]);
            let mesh = tuile_film::ground::prepared(mesh, how).0;
            let source = self
                .resident
                .get(tile)
                .and_then(|f| f.geometry.refs.as_ref())
                .map(|refs| u32::from(refs.terrain.level));
            stitching.enter(key, source, &mesh);
            keys.push(key);
        }
        stitching.frame(&keys);
        Some(tuile_film::ground::Ground::of(&stitching, &keys))
    }

    /// See [`crate::Session::ground`].
    pub(crate) fn ground(
        &mut self,
        how: tuile_film::ground::Prepare,
    ) -> Option<tuile_film::ground::Ground> {
        let selected = self.selected_ground()?;
        let ground = self.drawer.ground(&selected, how);
        tracing::debug!(memory = ?self.ground_memory(), "ground");
        Some(ground)
    }

    /// See [`crate::Session::selected_ground`].
    pub(crate) fn selected_ground(&self) -> Option<Selected> {
        let grounds = self.grounds.as_ref()?;
        Some(Selected::new(
            drawn_tiles(&self.scene)
                .into_iter()
                .filter_map(|tile| {
                    let (_, kept) = grounds.kept.get(&tile)?;
                    Some(SelectedTile {
                        tile,
                        kept: Arc::clone(kept),
                        source: self
                            .resident
                            .get(&tile)
                            .and_then(|f| f.geometry.refs.as_ref())
                            .map(|refs| u32::from(refs.terrain.level)),
                    })
                })
                .collect(),
        ))
    }

    /// See [`crate::Session::selection_digest`].
    pub(crate) fn selection_digest(&self) -> u64 {
        tuile_core::determinism::digest(drawn_tiles(&self.scene).iter().map(|t| t.0))
    }

    /// See [`crate::Session::ground_memory`].
    pub(crate) fn ground_memory(&self) -> Option<GroundMemory> {
        let grounds = self.grounds.as_ref()?;
        let (prepared_tiles, prepared_bytes) = self.drawer.prepared();
        Some(GroundMemory {
            kept_tiles: grounds.kept.len(),
            kept_bytes: grounds.kept.values().map(|(_, k)| k.heap_bytes()).sum(),
            prepared_tiles,
            prepared_bytes,
            drawn_bytes: self.drawer.built(),
        })
    }

    /// See [`crate::Session::ahead`].
    pub(crate) fn ahead(&mut self, views: Vec<ViewStateParams>) -> Result<(), FrameError> {
        // Certain, every one; a batch has no clock, so each is due in its
        // order, a microsecond after the one before.
        let views: Vec<AheadView> = views
            .into_iter()
            .zip(1u64..)
            .map(|(v, order)| AheadView::certain(v.into(), order))
            .collect();
        if self
            .stream
            .send(ClientMessage::Ahead {
                views,
                reach: Reach::default(),
                model: 0,
            })
            .is_err()
        {
            return Err(hung_up(&mut self.stream));
        }
        Ok(())
    }

    /// Resolves one frame for the given views, done when it has
    /// converged. How long that may take is the caller's to bound
    /// ([`SessionConfig::frame_timeout`]): this reads no clock.
    ///
    /// Multiple views are a union, not a choice: stereo pairs must share one
    /// selection or the eyes drift apart at LOD boundaries.
    pub(crate) async fn frame(&mut self, views: Vec<ViewStateParams>) -> Result<Frame, FrameError> {
        // The view this frame is a function of, printed before anything reads
        // it and in a form that round-trips. When two runs disagree about an
        // image, the first thing to rule out is that they were handed
        // different cameras — and ruling it out by argument rather than by
        // measurement is how a whole afternoon went into the wrong suspect.
        for v in &views {
            // Component by component rather than as one Debug string: a
            // camera that drifted in its third decimal is a different camera,
            // and a diff should say which axis moved.
            tuile_core::det!(
                "view",
                gen = self.generation + 1,
                pos_x = v.position.x,
                pos_y = v.position.y,
                pos_z = v.position.z,
                dir_x = v.direction.x,
                dir_y = v.direction.y,
                dir_z = v.direction.z,
                up_x = v.up.x,
                up_y = v.up.y,
                up_z = v.up.z,
                fovy = v.fovy_rad,
                vp_w = v.viewport_px.x,
                vp_h = v.viewport_px.y,
            );
        }
        // Given up before it starts: nothing is sent, nothing loaded.
        if self.config.cancel.is_cancelled() {
            return Err(FrameError::Cancelled);
        }
        let views: Vec<ViewState> = views.into_iter().map(Into::into).collect();

        // One camera, one generation. The server echoes it on every `Select`,
        // and until the echo catches up a selection may still describe the
        // previous camera — it keeps traversing as tiles land, so a stale
        // `Select` can arrive *and* look complete.
        self.generation += 1;
        let generation = self.generation;
        if self
            .stream
            .send(ClientMessage::ViewerState { views, generation })
            .is_err()
        {
            return Err(hung_up(&mut self.stream));
        }

        let finisher = Finisher {
            memo: Arc::clone(&self.textures),
            dataset: self.config.dataset.clone(),
            bake_max_size: self.config.bake_max_size,
            finish: self.config.finish,
            provenance: self.provenance.clone(),
            shedding: self.shedding.clone(),
            max_visits: u64::from(self.config.traversal.max_visits),
            work: Arc::clone(&self.work),
            watch: Arc::clone(&self.watch),
        };
        let Self {
            stream,
            held,
            resident,
            scene,
            grounds,
            ..
        } = self;
        let mut errors: Vec<(Option<TileId>, String)> = Vec::new();

        // A frame waits on its loads for as long as they take — minutes, on
        // a cold store — and a host that gave up is not kept waiting for
        // them: the wait ends when the flag is raised, the frame half
        // converged, and the session with it ([`SessionConfig::cancel`]).
        let cancel = self.config.cancel.clone();
        let converging = converge(
            stream,
            scene,
            held,
            resident,
            grounds.as_mut(),
            &finisher,
            generation,
            &mut errors,
        );
        let Some(pumped) = unless_cancelled(&cancel, converging).await else {
            return Err(FrameError::Cancelled);
        };
        match pumped {
            Ok(()) => {}
            // The stream closing on us is normally "the server went away", and
            // was reported as exactly that — which is useless when the server
            // has just told us, in the message before it stopped, which
            // resource it could not load and why. A load failure ENDS a batch
            // session (`FailurePolicy::EndSession`), so this is the ordinary
            // path for it, and the reason has to survive the closure.
            Err(_closed) if !errors.is_empty() => {}
            // Ended on a send the server no longer heard (an `Ack`), its
            // reason still unread in the stream: [`hung_up`] reads it.
            Err(_closed) => return Err(hung_up(stream)),
        }

        let drawn = drawn_tiles(&self.scene);
        tuile_core::det!(
            "converged",
            gen = generation,
            selected = drawn.len(),
            sel_digest = tuile_core::determinism::digest(drawn.iter().map(|t| t.0)),
            resident = self.resident.len(),
            errors = errors.len(),
            deferred = self.scene.stats().deferred_subtrees,
            gaps = self.scene.stats().gaps,
        );
        if self.config.fail_on_tile_errors && !errors.is_empty() {
            let first = errors
                .first()
                .map(|(_, message)| message.clone())
                .unwrap_or_default();
            return Err(FrameError::TilesFailed {
                count: errors.len(),
                first,
            });
        }

        // The draw set, resolved against what is finished. A drawn tile with
        // no finished geometry is not a tile to skip — it is the batch
        // contract broken (I13: a frame is ready only when everything it
        // draws is held).
        let mut missing: Option<TileId> = None;
        let mut missing_count = 0usize;
        let tiles: Vec<Arc<TileGeometry>> = drawn
            .iter()
            .filter_map(|tile| match self.resident.get(tile) {
                Some(finished) => Some(Arc::clone(&finished.geometry)),
                None => {
                    missing_count += 1;
                    missing.get_or_insert(*tile);
                    None
                }
            })
            .collect();
        if let Some(first) = missing {
            return Err(FrameError::MissingContent {
                count: missing_count,
                first,
            });
        }

        let reused = tiles.iter().filter(|t| t.memoized.is_some()).count();
        self.watch.resolved(Resolved {
            tiles: tiles.len(),
            reused,
            resident: self.resident.len(),
        });

        // The frame is whole: what it did not need may go now, down to what
        // the session keeps — announced back as evictions, taken in at the
        // next frame. Its tiles are held by the frame itself meanwhile.
        if let Some(bytes) = self.config.release_beyond {
            if self
                .stream
                .send(ClientMessage::ReleaseBeyond { bytes })
                .is_err()
            {
                return Err(hung_up(&mut self.stream));
            }
        }
        Ok(Frame::with_memo(
            self.config.dataset.as_str(),
            tiles,
            Arc::clone(&self.textures),
        ))
    }
}

/// What `work` comes to, or `None` as soon as `cancel` is raised.
async fn unless_cancelled<T>(cancel: &Cancel, work: impl Future<Output = T>) -> Option<T> {
    let mut work = std::pin::pin!(work);
    let mut cancelled = std::pin::pin!(cancel.cancelled());
    std::future::poll_fn(|cx| match work.as_mut().poll(cx) {
        Poll::Ready(done) => Poll::Ready(Some(done)),
        Poll::Pending => cancelled.as_mut().poll(cx).map(|()| None),
    })
    .await
}

/// The bytes the ground a camera is kept over takes
/// ([`crate::Session::ground_memory`]): vertices and indices, not the maps' own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GroundMemory {
    /// Every resident tile's terrain, as kept for [`crate::Session::ground`].
    pub kept_tiles: usize,
    pub kept_bytes: usize,
    /// The tiles last drawn, as prepared (skirts, smoothing) and held for
    /// stitching, with each tile as grounds read it, cut into cells — kept
    /// from one ground to the next.
    pub prepared_tiles: usize,
    pub prepared_bytes: usize,
    /// The ground it returned: its tiles as heights are read off them, with
    /// their cells. The stitching keeps them and the ground shares them, so
    /// they are in `prepared_bytes` too.
    pub drawn_bytes: usize,
}

/// What is kept of the resident tiles' terrain ([`crate::Session::keep_ground`]).
#[derive(Default)]
struct Grounds {
    /// Each tile's, with the arrival of the mesh it was kept from — a tile
    /// that came again is told from the one before it — shared with the
    /// grounds being built of it ([`crate::Session::selected_ground`]).
    kept: HashMap<TileId, (u64, Arc<crate::ground::Kept>)>,
    /// Each tile's mesh as it came, when asked
    /// ([`crate::Session::keep_ground_and_meshes`]).
    as_it_came: Option<HashMap<TileId, (DVec3, Arc<DecodedMesh>)>>,
}

/// What the session holds of the stream, kept across frames: each mesh and
/// drape with the arrival it came by and the generation it was delivered
/// at, until the server evicts it.
#[derive(Default)]
pub(crate) struct Held {
    pub(crate) meshes: HashMap<TileId, (u64, Arc<DecodedTileContent>)>,
    drapes: HashMap<ResourceId, (u64, Arc<DrapeContent>)>,
    /// The generation each held resource came with: what a `Cancel` names.
    gens: HashMap<ResourceId, Generation>,
    /// Counts the deliveries, so that a resource that came again is told
    /// from the one before it.
    arrivals: u64,
    /// The ground kept of each held mesh that was shed as it loaded, handed
    /// over by the loader ([`crate::shed::Shedding::take`]) when it was
    /// delivered.
    ground: HashMap<TileId, KeptTile>,
}

impl Held {
    /// Takes in one delivery; returns the bytes it is acknowledged with.
    fn deliver(&mut self, resource: ResourceId, gen: Generation, content: ResourceContent) -> u64 {
        self.arrivals += 1;
        self.gens.insert(resource, gen);
        match content {
            ResourceContent::Mesh(mesh) => {
                let bytes = mesh.cost().gpu.0;
                self.meshes.insert(resource.tile(), (self.arrivals, mesh));
                bytes
            }
            ResourceContent::Drape(drape) => {
                let bytes = drape.cost().gpu.0;
                self.drapes.insert(resource, (self.arrivals, drape));
                bytes
            }
            // A bake draws no sea, and never says it does: the order is
            // acknowledged at its estimate and kept nowhere.
            ResourceContent::Sea(order) => order.cost().gpu.0,
        }
    }

    /// Lets one resource go.
    fn forget(&mut self, resource: ResourceId) {
        self.gens.remove(&resource);
        match resource {
            ResourceId::Mesh(tile) => {
                self.meshes.remove(&tile);
                self.ground.remove(&tile);
            }
            ResourceId::Drape { .. } => {
                self.drapes.remove(&resource);
            }
            // A bake holds no sea of its own: it is derived where it is drawn.
            ResourceId::Sea { .. } => {}
        }
    }

    /// What a draw item is made of, as held: its mesh's arrival and each
    /// worn drape's. `None` while one of them is not held.
    fn dressing(&self, item: &DrawItem) -> Option<Dressing> {
        let (mesh, _) = self.meshes.get(&item.mesh.tile())?;
        let drapes = item
            .drapes
            .iter()
            .map(|c| self.drapes.get(&c.resource).map(|(a, _)| (c.resource, *a)))
            .collect::<Option<Vec<_>>>()?;
        Some(Dressing {
            mesh: *mesh,
            drapes,
        })
    }
}

/// What a finished tile was finished from: the arrival of its mesh and of
/// each drape it wears. Two equal dressings make the same tile.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Dressing {
    mesh: u64,
    drapes: Vec<(ResourceId, u64)>,
}

/// A drawn tile, finished, with the dressing it was finished from.
struct Finished {
    dressing: Dressing,
    geometry: Arc<TileGeometry>,
}

/// The tiles a frame draws: every drawn mesh but a fallback (a coarser
/// ancestor standing in for ground that is not its own), in the draw set's
/// order — by tile.
fn drawn_tiles(scene: &SceneState) -> Vec<TileId> {
    drawn_items(scene).map(|item| item.mesh.tile()).collect()
}

fn drawn_items(scene: &SceneState) -> impl Iterator<Item = &DrawItem> {
    scene
        .draw()
        .items
        .iter()
        .filter(|item| item.role != Role::Fallback)
}

/// A tape pose as the traversal's own camera.
///
/// One conversion, in one place. It was written out by hand at every call
/// site, and a consumer that transcribes four vectors is a consumer that can
/// transcribe them wrongly — the failure being a pack that answers no camera,
/// which costs a whole execution to discover.
pub fn pose_view(pose: &tuile_tape::Frame, viewport: (f64, f64)) -> ViewStateParams {
    ViewStateParams::perspective(
        DVec3::from_array(pose.position),
        DVec3::from_array(pose.direction),
        DVec3::from_array(pose.up),
        glam::dvec2(viewport.0, viewport.1),
        pose.fovy,
    )
}

/// A tape pose as the traversal's views of one frame: the camera's and,
/// when there is a sun (`to_sun`, a unit vector toward it from the Earth's
/// centre), one more that selects what casts a shadow into it
/// ([`tuile_core::traversal::Casting`]), its reach the one a film draws
/// shadows to from that eye ([`tuile_core::sun_map::shadow_reach`]).
///
/// Two views, not one that is both: a casting view's ground is drawn in the
/// sun's map alone, and asks for no picture past the coarsest.
pub fn frame_views(
    pose: &tuile_tape::Frame,
    viewport: (f64, f64),
    to_sun: Option<glam::DVec3>,
) -> Vec<ViewStateParams> {
    let camera = pose_view(pose, viewport);
    let Some(to_sun) = to_sun else {
        return vec![camera];
    };
    let height = tuile_core::geo::ecef_to_geodetic(camera.position).height;
    let mut casting = camera;
    casting.casting = Some(tuile_core::traversal::Casting {
        to_sun,
        reach: tuile_core::sun_map::shadow_reach(height),
        sweep: None,
        priced_at: None,
    });
    vec![camera, casting]
}

/// What of a budget decides what a frame contains, as one line: the
/// policy, the floor, how far imagery may climb above its terrain and the
/// size of a drape. Its throughput settings (loads in flight, local reads,
/// timeouts) decide how fast, never what, and are left out.
pub fn budget_settings(budget: &BudgetConfig) -> String {
    format!(
        "policy={:?} pinned={:?} imagery_cap={} drape_side={} imagery_px={}",
        budget.policy,
        budget.pinned_level,
        budget.imagery_cap(),
        budget.max_drape_side,
        budget.imagery_tile_px,
    )
}

/// A server and its stream, the server on the heap from the start: it is
/// tens of kilobytes by value, and each function that handed it on would
/// hold copies of it on a stack that is a megabyte in wasm.
fn served(
    tree: Box<dyn TileTree>,
    loader: Arc<dyn TileLoader>,
    traversal: Config,
    budget: BudgetConfig,
) -> std::io::Result<(InProcessStream, Box<GeometryServer>)> {
    match in_process_with(tree, loader, traversal, budget) {
        Ok((stream, server)) => Ok((stream, Box::new(server))),
        Err(e) => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            e.to_string(),
        )),
    }
}

/// Why a session whose server no longer hears it ended: the failure the
/// server named before it went, or, when it named none, that it hung up.
///
/// A load failure ends a batch session (`FailurePolicy::EndSession`): the
/// server says which resource failed and why, then stops. A send that finds
/// it gone races that stop — the server can end before the consumer's
/// first word, on a load it started of its own — and the hang-up is then
/// the failure's consequence, never to be returned in its place.
///
/// The one place a frame ends on a closed stream: every such path comes
/// here, and nothing else says the server hung up.
fn hung_up(stream: &mut InProcessStream) -> FrameError {
    let said = said_before_leaving(stream);
    match said.first() {
        Some((_, first)) => FrameError::TilesFailed {
            count: said.len(),
            first: first.clone(),
        },
        None => FrameError::ServerGone,
    }
}

/// The failures a server that no longer hears its consumer named before it
/// went, read from what it sent, without waiting.
///
/// Nothing is missed by not waiting: a server sends everything it says
/// before its loop ends, and drops its end of the stream only then — so
/// once a send has failed, all it said is already in the stream.
fn said_before_leaving(stream: &mut InProcessStream) -> Vec<(Option<TileId>, String)> {
    let mut said = Vec::new();
    while let Some(Some(message)) = stream.next_message().now_or_never() {
        if let ServerMessage::Error { resource, message } = message {
            said.push((resource.map(|r| r.tile()), message));
        }
    }
    said
}

/// How the session finishes a tile: everything a finish needs that is the
/// session's rather than the tile's.
struct Finisher {
    /// The traversal's bound on nodes visited, to tell progress whether a
    /// selection reached it. Read by nothing that decides.
    max_visits: u64,
    memo: Arc<TextureMemo>,
    dataset: String,
    bake_max_size: u32,
    finish: Finish,
    provenance: Option<Arc<tuile_planetary::Provenance>>,
    /// Where a shed mesh's ground is read again ([`crate::shed`]).
    shedding: Option<Arc<Shedding>>,
    /// Where tiles are finished.
    work: Arc<dyn Offload>,
    watch: Arc<dyn Watch>,
}

/// A tile finished on the pool: the tile, the dressing it was finished
/// from, the result, and its ground when one is kept.
type Finishing = (TileId, Dressing, TileGeometry, Option<KeptTile>);

/// The tiles being finished, taken in as each one is.
type Finishings = FuturesUnordered<LocalBoxFuture<'static, Result<Finishing, oneshot::Canceled>>>;

/// Drives one frame to readiness on a stream that outlives it.
///
/// Three conditions, all necessary: the server reports the frame ready
/// (`frame_ready`: every mesh and drape it draws is held, I13), the draw set
/// it reports answers the camera just sent — waiting only on the first
/// renders the previous camera's ground whenever a stale `Select` lands
/// first — and every drawn tile is finished from the dressing it is drawn
/// in.
#[allow(clippy::too_many_arguments)]
async fn converge(
    stream: &mut InProcessStream,
    scene: &mut SceneState,
    held: &mut Held,
    resident: &mut HashMap<TileId, Finished>,
    mut grounds: Option<&mut Grounds>,
    finisher: &Finisher,
    generation: u64,
    errors: &mut Vec<(Option<TileId>, String)>,
) -> Result<(), StreamError> {
    // Finishing a tile — composing its 2048² mosaic and encoding it — is the
    // cost of a frame, and it used to run inline on the thread that also
    // receives the stream: frame 1 of a bake spent 106 s composing 273
    // drapes on one core of eight. It is handed to the shell's workers — a
    // dedicated pool of one thread per core on a machine — while the pump
    // keeps receiving.
    //
    // Each tile's result does not depend on any other's: only the order
    // tiles are finished in changes, and `resident` is a map.
    let mut finishing = Finishings::new();
    // The dressing each tile's latest finish was started from: a finish that
    // comes back from an older one is not taken in.
    let mut started: HashMap<TileId, Dressing> = HashMap::new();
    loop {
        let ready = scene.generation() >= generation && scene.frame_ready();
        if ready {
            // Every drawn tile, from what it is drawn in.
            for item in drawn_items(scene) {
                start_finish(
                    item,
                    held,
                    resident,
                    &mut started,
                    grounds.as_deref(),
                    finisher,
                    &mut finishing,
                );
            }
            if finishing.is_empty() {
                return Ok(());
            }
        }
        // What this wait is on, for whoever asks while it lasts: a message of
        // the server, or a tile finished on the pool.
        finisher.watch.finishing(finishing.len() as u64);
        let _waiting = finisher.watch.waits(
            if ready {
                "converge.finish"
            } else {
                "converge.message"
            },
            format!("generation {generation}, {} finishing", finishing.len()),
        );
        match next_event(stream, &mut finishing, ready).await {
            Event::Finished(finished) => {
                match finished {
                    Ok((tile, dressing, geometry, kept)) => {
                        if started.get(&tile) == Some(&dressing) {
                            started.remove(&tile);
                            if let (Some(grounds), Some(kept)) = (grounds.as_deref_mut(), kept) {
                                if let (Some(meshes), Some(mesh)) =
                                    (grounds.as_it_came.as_mut(), kept.as_it_came)
                                {
                                    meshes.insert(tile, (kept.kept.origin(), mesh));
                                }
                                grounds.kept.insert(tile, (dressing.mesh, kept.kept));
                            }
                            resident.insert(
                                tile,
                                Finished {
                                    dressing,
                                    geometry: Arc::new(geometry),
                                },
                            );
                        }
                    }
                    // A finish that went away is a bug, not a missing tile to
                    // wait for: say so and let the frame fail rather than hang.
                    Err(e) => errors.push((None, format!("finishing a tile: {e}"))),
                }
            }
            Event::Said(message) => {
                let Some(message) = message else {
                    return Err(StreamError::Closed);
                };
                scene.apply(&message);
                {
                    let stats = scene.stats();
                    finisher.watch.pump(PumpStats {
                        visited: u64::from(stats.visited),
                        max_visits: finisher.max_visits,
                        selected: u64::from(stats.selected),
                        requested: u64::from(stats.requested),
                        resident: resident.len() as u64,
                        finishing: finishing.len() as u64,
                    });
                }
                // The pump's own view of convergence, message by message.
                // `ready` is the condition that ENDS a frame, so a run that
                // saw it one message earlier than another kept a different
                // selection — and that is invisible from anywhere else.
                tuile_core::det!(
                    "pump",
                    gen_seen = scene.generation(),
                    gen_want = generation,
                    complete = scene.frame_ready(),
                    selected = scene.draw().items.len(),
                    resident = resident.len(),
                );
                match message {
                    // Once per residency, and never again — so this is the only
                    // moment a resource can be taken in. Acknowledged at once
                    // with what holding it costs: the budget counts it held.
                    ServerMessage::Content {
                        resource,
                        gen,
                        content,
                        ..
                    } => {
                        // The ground its loader kept, taken beside it — or
                        // none, for a mesh the server sent again without
                        // loading it: that one is read again when kept.
                        if let (ResourceId::Mesh(tile), Some(shedding)) =
                            (resource, &finisher.shedding)
                        {
                            match shedding.take(tile) {
                                Some(kept) => held.ground.insert(tile, kept),
                                None => held.ground.remove(&tile),
                            };
                        }
                        let bytes = held.deliver(resource, gen, content);
                        stream.send(ClientMessage::Ack {
                            resource,
                            gen,
                            bytes,
                        })?;
                    }
                    // Delivered, not yet taken in for good: dropped.
                    ServerMessage::Cancel { resources } => {
                        for (resource, gen) in resources {
                            if held.gens.get(&resource) == Some(&gen) {
                                held.forget(resource);
                            }
                        }
                    }
                    ServerMessage::Evict { resources } => {
                        for resource in resources {
                            held.forget(resource);
                            if let ResourceId::Mesh(tile) = resource {
                                resident.remove(&tile);
                                started.remove(&tile);
                                if let Some(grounds) = grounds.as_deref_mut() {
                                    grounds.kept.remove(&tile);
                                    if let Some(meshes) = grounds.as_it_came.as_mut() {
                                        meshes.remove(&tile);
                                    }
                                }
                            }
                        }
                    }
                    ServerMessage::Error { resource, message } => {
                        errors.push((resource.map(|r| r.tile()), message));
                    }
                    // Started early: a tile drawn exactly, in drapes of its
                    // own, is finished while the rest of the frame loads. A
                    // dressing that changes before the frame is ready is
                    // finished again; the texture memo spares a repeat.
                    ServerMessage::Select {
                        generation: answered,
                        ..
                    } if answered >= generation => {
                        for item in drawn_items(scene) {
                            let own = item.role == Role::Exact
                                && item.drapes.iter().all(|c| {
                                    c.resource.tile() == item.mesh.tile()
                                        && c.uv == tuile_core::budget::UvTransform::IDENTITY
                                });
                            if own {
                                start_finish(
                                    item,
                                    held,
                                    resident,
                                    &mut started,
                                    grounds.as_deref(),
                                    finisher,
                                    &mut finishing,
                                );
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

/// What a frame's pump wakes on.
#[allow(
    clippy::large_enum_variant,
    reason = "one at a time, on the stack, matched where it is made: a box would be an \
              allocation for each tile and gain nothing"
)]
enum Event {
    /// A tile finished, or its finish went away unanswered.
    Finished(Result<Finishing, oneshot::Canceled>),
    /// The server's next message; `None` when it is gone.
    Said(Option<ServerMessage>),
}

/// The next of the two: a finished tile first, and a message only while the
/// frame is not `ready` — `finishing` then holds one at least.
async fn next_event(
    stream: &mut InProcessStream,
    finishing: &mut Finishings,
    ready: bool,
) -> Event {
    std::future::poll_fn(|cx| {
        if let Poll::Ready(Some(finished)) = finishing.poll_next_unpin(cx) {
            return Poll::Ready(Event::Finished(finished));
        }
        if ready {
            return Poll::Pending;
        }
        stream.poll_message(cx).map(Event::Said)
    })
    .await
}

/// Starts finishing `item` on the pool, unless it is finished, or being
/// finished, from the dressing it is drawn in.
fn start_finish(
    item: &DrawItem,
    held: &Held,
    resident: &HashMap<TileId, Finished>,
    started: &mut HashMap<TileId, Dressing>,
    grounds: Option<&Grounds>,
    finisher: &Finisher,
    finishing: &mut Finishings,
) {
    let tile = item.mesh.tile();
    let Some(dressing) = held.dressing(item) else {
        return;
    };
    if resident.get(&tile).is_some_and(|f| f.dressing == dressing)
        || started.get(&tile) == Some(&dressing)
    {
        return;
    }
    let Some((_, mesh)) = held.meshes.get(&tile) else {
        return;
    };
    let mesh = Arc::clone(mesh);
    let drapes: HashMap<ResourceId, Arc<DrapeContent>> = item
        .drapes
        .iter()
        .filter_map(|c| {
            held.drapes
                .get(&c.resource)
                .map(|(_, d)| (c.resource, Arc::clone(d)))
        })
        .collect();
    // The ground is kept once per mesh that came, whatever it wears: handed
    // over by a loader that shed the mesh, read again when it handed none,
    // or kept here from the mesh as it came.
    let keep_ground =
        grounds.is_some_and(|g| g.kept.get(&tile).map(|(a, _)| *a) != Some(dressing.mesh));
    let keep_meshes = keep_ground && grounds.is_some_and(|g| g.as_it_came.is_some());
    let ground = if !keep_ground {
        GroundFrom::None
    } else if let Some(kept) = held.ground.get(&tile) {
        GroundFrom::Handed(kept.clone())
    } else if mesh.meshes.is_empty() {
        match &finisher.shedding {
            Some(shedding) if !mesh.shed.is_empty() => GroundFrom::Reread(Arc::clone(shedding)),
            _ => GroundFrom::None,
        }
    } else {
        GroundFrom::Build
    };
    started.insert(tile, dressing.clone());
    let item = item.clone();
    let memo = Arc::clone(&finisher.memo);
    let dataset = finisher.dataset.clone();
    let provenance = finisher.provenance.clone();
    let (bake_max_size, how) = (finisher.bake_max_size, finisher.finish);
    let reread = match &ground {
        GroundFrom::Reread(shedding) => Some(Arc::clone(shedding)),
        _ => None,
    };
    let finish = move |reread: Option<KeptTile>| {
        // The ground a camera is kept over, before a finish by identity
        // lets the mesh go. Kept beside the finish, rather than on the
        // thread that receives the stream.
        let kept = match ground {
            GroundFrom::None => None,
            GroundFrom::Handed(kept) => Some(kept),
            GroundFrom::Reread(_) => reread,
            GroundFrom::Build => mesh
                .meshes
                .first()
                .map(|first| KeptTile::of(tile, mesh.local_origin_ecef, first, keep_meshes)),
        };
        let dressed = dress_for(&mesh, &item, &drapes, how);
        let geometry = finish_dressed_as(
            &memo,
            &dataset,
            tile,
            dressed,
            bake_max_size,
            provenance.as_deref(),
            how,
        );
        (geometry, kept)
    };
    finishing.push(match reread {
        Some(shedding) => {
            let work = Arc::clone(&finisher.work);
            async move {
                let reread = shedding.reread(tile).await;
                let (geometry, kept) = submitted(&*work, move || finish(reread)).await?;
                Ok::<Finishing, oneshot::Canceled>((tile, dressing, geometry, kept))
            }
            .boxed_local()
        }
        // Handed over now, not when the pump next waits.
        None => {
            let finished = submitted(&*finisher.work, move || finish(None));
            async move {
                let (geometry, kept) = finished.await?;
                Ok::<Finishing, oneshot::Canceled>((tile, dressing, geometry, kept))
            }
            .boxed_local()
        }
    });
}

/// `job` handed to `work` at once; its value when it is done.
pub(crate) fn submitted<T: Send + 'static>(
    work: &dyn Offload,
    job: impl FnOnce() -> T + Send + 'static,
) -> oneshot::Receiver<T> {
    let (done, result) = oneshot::channel();
    work.submit(Box::new(move || {
        let _ = done.send(job());
    }));
    result
}

/// Where a finished tile's ground comes from.
enum GroundFrom {
    /// Nowhere: none is kept, or it is kept already.
    None,
    /// Its loader kept it and handed it over.
    Handed(KeptTile),
    /// Its mesh was shed and nothing was handed over: read again.
    Reread(Arc<Shedding>),
    /// Its mesh came whole: kept from it.
    Build,
}
