// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright lapoule.dev

//! A chunk's bake and convergence, against a tile store shared by every bake
//! of the process.
//!
//! A bake by reference writes its tiles to the tile store and its pack names
//! them; the store's buffer is then flushed, and the chunk is converged: every
//! tile its pack names gathered from the store into one extract, beside the
//! film's other working files, for its render to read. [`Baking::bake`] does
//! the three in that order, on threads of their own, and watches them:
//!
//! - **A bake that stops moving.** The bake strikes a [`Pulse`] each time it
//!   moves on (a frame placed, a tile fetched). Silent for longer than
//!   [`Watch::silence`], its try ends. An engine's heartbeat does not see
//!   this: it says the worker is alive, not that the work moves on, and a
//!   flush has hung for an hour under a live heartbeat.
//! - **A flush that never returns.** Given [`Watch::flush_within`]: past it,
//!   the try ends.
//! - **A convergence that never returns.** Given [`Watch::converge_within`].
//!
//! Each of them is [`Failed::once`]: the step is tried again by whichever
//! engine runs it, under its own retry policy and its own attempt bound. And
//! the work left behind, which no thread can be made to drop, keeps the store
//! it was given: the store is set aside ([`TileStores`]), and the next try
//! opens a fresh one rather than hang on the same zone. The process is never
//! killed for it — an app's process is the app. A worker on a farm, which may
//! leave, reads [`TileStores::set_aside`] and leaves once it is idle.
//!
//! A tile the pack names and the store does not hold fails the convergence
//! ([`Converge::Missing`]); only a bake fetches tiles, so the next try bakes
//! the pack anew.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tuile_film::make::Failed;
use tuile_film::parts::Stretch;

/// Struck by a bake each time it moves on.
#[derive(Debug)]
pub struct Pulse {
    began: Instant,
    /// Milliseconds after `began` of the last strike.
    last: AtomicU64,
}

impl Default for Pulse {
    fn default() -> Self {
        Self::new()
    }
}

impl Pulse {
    pub fn new() -> Self {
        Self {
            began: Instant::now(),
            last: AtomicU64::new(0),
        }
    }

    /// The work moved on.
    pub fn strike(&self) {
        let now = self.began.elapsed().as_millis() as u64;
        self.last.fetch_max(now, Ordering::Relaxed);
    }

    /// How long since the last strike, or since the pulse was made.
    pub fn silent_for(&self) -> Duration {
        let last = Duration::from_millis(self.last.load(Ordering::Relaxed));
        self.began.elapsed().saturating_sub(last)
    }
}

/// Set when a try is given up: work that reads it stops early rather than
/// run on for nothing. Work that does not read it is left to end alone.
#[derive(Debug, Default, Clone)]
pub struct GivenUp(Arc<AtomicBool>);

impl GivenUp {
    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    fn set(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// How long each part of a chunk's bake may go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Watch {
    /// How long a bake may go without striking its pulse.
    pub silence: Duration,
    /// How long the flush may take. `None`: as long as it does, the engine's
    /// attempt bound standing for it.
    pub flush_within: Option<Duration>,
    /// How long the convergence may take. `None`: as long as it does.
    pub converge_within: Option<Duration>,
}

impl Watch {
    /// How often a wait looks at the pulse: a tenth of the silence allowed,
    /// within 10 ms and 1 s.
    fn tick(&self) -> Duration {
        (self.silence / 10).clamp(Duration::from_millis(10), Duration::from_secs(1))
    }
}

/// Why a convergence put no extract.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Converge {
    /// The pack names tiles the store does not hold: the pack is to be baked
    /// again, which fetches them.
    Missing(String),
    /// Anything else, to be tried as it fails.
    Failed(Failed),
}

/// What bakes a chunk against a tile store `S`, flushes it, and converges
/// the chunk from it. Each is called on a thread of its own, and blocks it.
pub trait Chunk: Send + Sync + 'static {
    /// The tile store: what a bake writes its tiles to and a convergence
    /// reads them from.
    type Store: Send + Sync + 'static;
    /// Opens a store. `None`: there is no store to bake by reference into.
    fn open(&self) -> Result<Option<Self::Store>, String>;
    /// Bakes `frames` into the pack written at `out`, striking `pulse` as it
    /// goes, its tiles into `store` when there is one.
    fn bake(
        &self,
        store: Option<&Self::Store>,
        frames: Stretch,
        out: &Path,
        pulse: &Pulse,
        given_up: &GivenUp,
    ) -> Result<(), Failed>;
    /// Publishes whatever `store` still buffers.
    fn flush(&self, store: &Self::Store) -> Result<(), String>;
    /// Gathers every tile the pack at `pack` names from `store` into the
    /// chunk's extract, put where its render reads it.
    fn converge(&self, store: &Self::Store, frames: Stretch, pack: &Path) -> Result<(), Converge>;
}

/// A store as it is shared: set aside once a try leaves work behind on it.
struct Held<S> {
    store: Arc<S>,
    set_aside: AtomicBool,
}

/// The tile store every bake of the process reads through, opened on first
/// use — so what it downloaded is not downloaded again — and opened anew
/// after a try left work behind on it.
pub struct TileStores<S> {
    current: Mutex<Option<Arc<Held<S>>>>,
    opened: AtomicU64,
    set_aside: AtomicU64,
}

impl<S> Default for TileStores<S> {
    fn default() -> Self {
        Self {
            current: Mutex::new(None),
            opened: AtomicU64::new(0),
            set_aside: AtomicU64::new(0),
        }
    }
}

impl<S: Send + Sync + 'static> TileStores<S> {
    /// The store, opened by `open` if there is none yet or the one there is
    /// was set aside.
    fn get(
        &self,
        open: impl FnOnce() -> Result<Option<S>, String>,
    ) -> Result<Option<Arc<Held<S>>>, String> {
        let mut current = self
            .current
            .lock()
            .map_err(|_| "the tile store's lock was poisoned".to_string())?;
        if let Some(held) = current.as_ref() {
            if !held.set_aside.load(Ordering::Relaxed) {
                return Ok(Some(held.clone()));
            }
        }
        let fresh = open()?.map(|store| {
            Arc::new(Held {
                store: Arc::new(store),
                set_aside: AtomicBool::new(false),
            })
        });
        if fresh.is_some() {
            self.opened.fetch_add(1, Ordering::Relaxed);
        }
        current.clone_from(&fresh);
        Ok(fresh)
    }

    /// `held` is not handed to another try.
    fn put_aside(&self, held: &Held<S>) {
        if !held.set_aside.swap(true, Ordering::Relaxed) {
            self.set_aside.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// How many stores were opened.
    pub fn opened(&self) -> u64 {
        self.opened.load(Ordering::Relaxed)
    }

    /// How many stores were set aside, work left behind on each: a process
    /// that may leave can leave once it is idle, and take that work with it.
    pub fn set_aside(&self) -> u64 {
        self.set_aside.load(Ordering::Relaxed)
    }
}

/// How the bake of a chunk went.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Baked {
    pub bake_seconds: f64,
    pub flush_seconds: f64,
    pub converge_seconds: f64,
    /// Whether it was baked by reference into a store, and converged from it.
    pub converged: bool,
}

/// A chunk's bake, flush and convergence, watched.
pub struct Baking<C: Chunk> {
    pub chunk: Arc<C>,
    pub stores: Arc<TileStores<C::Store>>,
    pub watch: Watch,
}

/// Why a watched piece of work gave nothing.
enum Unfinished {
    Silent(Duration),
    TooLong(Duration),
    Panicked,
}

impl<C: Chunk> Baking<C> {
    pub fn new(chunk: C, watch: Watch) -> Self {
        Self {
            chunk: Arc::new(chunk),
            stores: Arc::new(TileStores::default()),
            watch,
        }
    }

    /// Bakes `frames` into the pack at `out`, flushes the store and
    /// converges the chunk from it. Blocks the calling thread.
    ///
    /// The store is flushed whether the bake succeeded or not: the tiles a
    /// failed bake fetched are as good as any. A try that leaves work behind
    /// sets its store aside; it fails [`Failed::once`] whatever the work.
    pub fn bake(&self, frames: Stretch, out: &Path) -> Result<Baked, Failed> {
        let held = self.stores.get(|| self.chunk.open()).map_err(|why| {
            Failed::once(format!("the tile store of {frames} did not open: {why}"))
        })?;
        let began = Instant::now();
        let baked = self.baked(held.as_ref(), frames, out);
        let bake_seconds = began.elapsed().as_secs_f64();
        let Some(held) = held else {
            return baked.map(|()| Baked {
                bake_seconds,
                flush_seconds: 0.0,
                converge_seconds: 0.0,
                converged: false,
            });
        };
        if let Err(failed) = &baked {
            if held.set_aside.load(Ordering::Relaxed) {
                // Its bake still holds the store: flushing it now would wait
                // on the very work that was given up.
                return Err(failed.clone());
            }
        }
        let began = Instant::now();
        let flushed = self.flushed(&held, frames);
        let flush_seconds = began.elapsed().as_secs_f64();
        baked?;
        flushed?;
        let began = Instant::now();
        self.converged(&held, frames, out)?;
        Ok(Baked {
            bake_seconds,
            flush_seconds,
            converge_seconds: began.elapsed().as_secs_f64(),
            converged: true,
        })
    }

    fn baked(
        &self,
        held: Option<&Arc<Held<C::Store>>>,
        frames: Stretch,
        out: &Path,
    ) -> Result<(), Failed> {
        let (chunk, store, out) = (
            self.chunk.clone(),
            held.map(|h| h.store.clone()),
            out.to_path_buf(),
        );
        let pulse = Arc::new(Pulse::new());
        let given_up = GivenUp::default();
        let (beating, giving_up) = (pulse.clone(), given_up.clone());
        let work = move || chunk.bake(store.as_deref(), frames, &out, &beating, &giving_up);
        match watched(
            work,
            Some(&pulse),
            None,
            self.watch.tick(),
            self.watch.silence,
        ) {
            Ok(baked) => baked,
            Err(unfinished) => {
                given_up.set();
                if let Some(held) = held {
                    self.stores.put_aside(held);
                }
                Err(Failed::once(said("the bake", frames, unfinished)))
            }
        }
    }

    fn flushed(&self, held: &Arc<Held<C::Store>>, frames: Stretch) -> Result<(), Failed> {
        let (chunk, store) = (self.chunk.clone(), held.store.clone());
        let work = move || chunk.flush(&store);
        match watched(
            work,
            None,
            self.watch.flush_within,
            self.watch.tick(),
            self.watch.silence,
        ) {
            Ok(flushed) => flushed.map_err(|why| {
                Failed::once(format!(
                    "the tile store's flush after {frames} failed: {why}"
                ))
            }),
            Err(unfinished) => {
                self.stores.put_aside(held);
                Err(Failed::once(said(
                    "the tile store's flush",
                    frames,
                    unfinished,
                )))
            }
        }
    }

    fn converged(
        &self,
        held: &Arc<Held<C::Store>>,
        frames: Stretch,
        out: &Path,
    ) -> Result<(), Failed> {
        let (chunk, store, pack) = (self.chunk.clone(), held.store.clone(), PathBuf::from(out));
        let work = move || chunk.converge(&store, frames, &pack);
        match watched(
            work,
            None,
            self.watch.converge_within,
            self.watch.tick(),
            self.watch.silence,
        ) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(Converge::Missing(what))) => Err(Failed::once(format!(
                "{frames} names tiles the store does not hold ({what}): its pack is baked again"
            ))),
            Ok(Err(Converge::Failed(failed))) => Err(failed),
            Err(unfinished) => {
                self.stores.put_aside(held);
                Err(Failed::once(said("the convergence", frames, unfinished)))
            }
        }
    }
}

fn said(what: &str, frames: Stretch, unfinished: Unfinished) -> String {
    match unfinished {
        Unfinished::Silent(silent) => format!(
            "{what} of {frames} was silent for {:.0} s, and was given up",
            silent.as_secs_f64()
        ),
        Unfinished::TooLong(within) => format!(
            "{what} of {frames} was still going after {:.0} s, and was given up",
            within.as_secs_f64()
        ),
        Unfinished::Panicked => format!("{what} of {frames} panicked"),
    }
}

/// `work` on a thread of its own, waited for until it ends, until `pulse`
/// is silent for longer than `silence`, or until `within`. Work given up
/// runs on, detached, and what it returns is dropped.
fn watched<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    pulse: Option<&Pulse>,
    within: Option<Duration>,
    tick: Duration,
    silence: Duration,
) -> Result<T, Unfinished> {
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("tuile-chunk".into())
        .spawn(move || {
            let _ = tx.send(work());
        });
    if spawned.is_err() {
        return Err(Unfinished::Panicked);
    }
    let began = Instant::now();
    loop {
        match rx.recv_timeout(tick) {
            Ok(done) => return Ok(done),
            Err(RecvTimeoutError::Disconnected) => return Err(Unfinished::Panicked),
            Err(RecvTimeoutError::Timeout) => {}
        }
        if let Some(pulse) = pulse {
            let silent = pulse.silent_for();
            if silent > silence {
                return Err(Unfinished::Silent(silent));
            }
        }
        if let Some(within) = within {
            if began.elapsed() > within {
                return Err(Unfinished::TooLong(within));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use tuile_film::make::Retry;

    const SHORT: Duration = Duration::from_millis(150);

    /// A store numbered by its opening, whose flush hangs when told to.
    struct Store {
        nth: u64,
        flushed: AtomicUsize,
    }

    /// What each part of the fake chunk does, per store opening.
    #[derive(Default)]
    struct Fake {
        opened: AtomicU64,
        /// The opening whose flush hangs.
        flush_hangs_on: Option<u64>,
        /// The opening whose bake goes silent.
        bake_silent_on: Option<u64>,
        /// The bake runs this long, striking its pulse every 20 ms.
        bake_for: Duration,
        /// The convergence finds tiles missing.
        missing: bool,
        /// The bake fails for good.
        bake_fails: bool,
        no_store: bool,
    }

    impl Chunk for Fake {
        type Store = Store;

        fn open(&self) -> Result<Option<Store>, String> {
            if self.no_store {
                return Ok(None);
            }
            let nth = self.opened.fetch_add(1, Ordering::Relaxed) + 1;
            Ok(Some(Store {
                nth,
                flushed: AtomicUsize::new(0),
            }))
        }

        fn bake(
            &self,
            store: Option<&Store>,
            _: Stretch,
            out: &Path,
            pulse: &Pulse,
            given_up: &GivenUp,
        ) -> Result<(), Failed> {
            if self.bake_fails {
                return Err(Failed::for_good("no such scene"));
            }
            if self.bake_silent_on.is_some() && store.map(|s| s.nth) == self.bake_silent_on {
                while !given_up.is_set() {
                    std::thread::sleep(Duration::from_millis(5));
                }
                return Err(Failed::once("given up"));
            }
            let began = Instant::now();
            while began.elapsed() < self.bake_for {
                std::thread::sleep(Duration::from_millis(20));
                pulse.strike();
            }
            std::fs::write(out, b"pack").map_err(|e| Failed::once(e.to_string()))
        }

        fn flush(&self, store: &Store) -> Result<(), String> {
            if Some(store.nth) == self.flush_hangs_on {
                std::thread::sleep(Duration::from_secs(3600));
            }
            store.flushed.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }

        fn converge(&self, _: &Store, _: Stretch, pack: &Path) -> Result<(), Converge> {
            if self.missing {
                return Err(Converge::Missing("2 tiles".into()));
            }
            match std::fs::read(pack) {
                Ok(bytes) if bytes == b"pack" => Ok(()),
                _ => Err(Converge::Failed(Failed::once("no pack"))),
            }
        }
    }

    fn watch() -> Watch {
        Watch {
            silence: SHORT,
            flush_within: Some(SHORT),
            converge_within: Some(SHORT),
        }
    }

    fn frames() -> Stretch {
        Stretch {
            first: 0,
            last: 449,
        }
    }

    fn out() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("scratch");
        let out = dir.path().join("pack.tuilepack");
        (dir, out)
    }

    #[test]
    fn a_chunk_is_baked_flushed_and_converged_through_one_store() {
        let baking = Baking::new(Fake::default(), watch());
        let (_dir, out) = out();
        for _ in 0..3 {
            let baked = baking.bake(frames(), &out).expect("baked");
            assert!(baked.converged);
        }
        assert_eq!((baking.stores.opened(), baking.stores.set_aside()), (1, 0));
    }

    #[test]
    fn a_hung_flush_fails_the_try_and_the_next_try_opens_a_fresh_store() {
        let fake = Fake {
            flush_hangs_on: Some(1),
            ..Default::default()
        };
        let baking = Baking::new(fake, watch());
        let (_dir, out) = out();
        let failed = baking.bake(frames(), &out).expect_err("hung");
        assert_eq!(failed.retry, Retry::Same);
        assert!(failed.why.contains("flush"), "{}", failed.why);
        assert_eq!(baking.stores.set_aside(), 1);
        baking.bake(frames(), &out).expect("baked on a fresh store");
        assert_eq!(baking.stores.opened(), 2);
    }

    #[test]
    fn a_silent_bake_is_given_up_and_its_store_set_aside() {
        let fake = Fake {
            bake_silent_on: Some(1),
            ..Default::default()
        };
        let baking = Baking::new(fake, watch());
        let (_dir, out) = out();
        let failed = baking.bake(frames(), &out).expect_err("silent");
        assert_eq!(failed.retry, Retry::Same);
        assert!(failed.why.contains("silent"), "{}", failed.why);
        assert_eq!(baking.stores.set_aside(), 1);
        baking.bake(frames(), &out).expect("baked on a fresh store");
        assert_eq!(baking.stores.opened(), 2);
    }

    #[test]
    fn a_bake_that_keeps_striking_runs_past_the_silence_allowed() {
        let fake = Fake {
            bake_for: SHORT * 4,
            ..Default::default()
        };
        let baking = Baking::new(fake, watch());
        let (_dir, out) = out();
        let baked = baking.bake(frames(), &out).expect("baked");
        assert!(baked.bake_seconds > (SHORT * 3).as_secs_f64());
        assert_eq!(baking.stores.set_aside(), 0);
    }

    #[test]
    fn missing_tiles_fail_the_try_so_that_the_next_one_bakes_again() {
        let fake = Fake {
            missing: true,
            ..Default::default()
        };
        let baking = Baking::new(fake, watch());
        let (_dir, out) = out();
        let failed = baking.bake(frames(), &out).expect_err("missing");
        assert_eq!(failed.retry, Retry::Same);
        assert!(failed.why.contains("baked again"), "{}", failed.why);
        // The store did nothing wrong: it is kept.
        assert_eq!(baking.stores.set_aside(), 0);
    }

    #[test]
    fn a_failed_bake_still_flushes_and_keeps_its_own_failure() {
        let fake = Fake {
            bake_fails: true,
            ..Default::default()
        };
        let baking = Baking::new(fake, watch());
        let (_dir, out) = out();
        let failed = baking.bake(frames(), &out).expect_err("failed");
        assert_eq!(failed.retry, Retry::Never);
        let held = baking
            .stores
            .get(|| Ok(None))
            .expect("store")
            .expect("held");
        assert_eq!(held.store.flushed.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn without_a_store_a_chunk_is_baked_and_not_converged() {
        let fake = Fake {
            no_store: true,
            ..Default::default()
        };
        let baking = Baking::new(fake, watch());
        let (_dir, out) = out();
        let baked = baking.bake(frames(), &out).expect("baked");
        assert!(!baked.converged);
        assert_eq!(baking.stores.opened(), 0);
    }
}
