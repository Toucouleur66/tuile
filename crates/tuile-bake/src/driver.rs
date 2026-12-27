// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The one driver of a bake: frames converged in their order, made ready in
//! any, written in their order again.
//!
//! One future, run by whoever has it to run: blocked on by a machine's
//! thread ([`crate::bake::bake_frames`]), polled by a page's event loop. The
//! two things it does beside converging — making a frame's tiles ready, and
//! writing it into the pack — are handed to an [`Offload`], so what works
//! for it is the shell's to lend: a pool of threads, a page's workers, or
//! nobody, and they are done where they are handed.
//!
//! # A stream, bounded
//!
//! A frame goes to be made ready the moment it has converged, and to the
//! pack the moment every frame before it is there. At most [`WRITE_LEAD`]
//! frames are converged and not yet written: past that the driver waits for
//! one to be, so what is held at once does not depend on the film's length.

use std::ops::Range;
use std::sync::Arc;
use std::task::{Context, Poll};

use async_trait::async_trait;
use futures_channel::oneshot;
use futures_util::stream::FuturesUnordered;
use futures_util::{FutureExt, StreamExt};
use tuile_core::offload::Offload;
use tuile_core::traversal::ViewStateParams;
use tuile_pack::PackWriter;

use crate::engine::{frame_views, submitted};
use crate::stages::{coming, InOrder, Order, Ready, Selecting, ToReady, Took};
use crate::watch::{At, Watch};
use crate::Frame;

/// How many frames may be selected and not yet written: the most frames'
/// tiles a bake holds at once beyond the one being converged.
const WRITE_LEAD: usize = 8;

/// Where a bake's frames come from: each one's camera, and what it converges
/// on. The shell's, for what it takes to answer: a session and a host's own
/// pose source on a machine, an engine and a document's poses in a page.
#[async_trait(?Send)]
pub(crate) trait Shots {
    /// The pose to bake as frame `number`.
    async fn pose(&mut self, number: u32) -> Result<tuile_tape::Frame, String>;

    /// The poses of frames `numbers`, as far as they are known already.
    fn ahead(&mut self, numbers: Range<u32>) -> Vec<tuile_tape::Frame>;

    /// The sun of frame `number`, for what casts a shadow into it.
    fn sun(&mut self, number: u32) -> Option<glam::DVec3>;

    /// How many frames ahead are announced.
    fn frames_ahead(&self) -> usize;

    /// Announces the views of frames to come.
    fn announce(&mut self, views: Vec<ViewStateParams>) -> Result<(), String>;

    /// The frame `views` converge on ([`frame_views`]), within the time the
    /// shell gives one.
    async fn converge(&mut self, views: Vec<ViewStateParams>) -> Result<Frame, String>;

    /// How long the last pose and the last frame took, by the shell's clock.
    fn took(&self) -> Took;
}

/// Who works for a bake and who is told how it goes.
#[derive(Clone)]
pub(crate) struct Crew {
    pub work: Arc<dyn Offload>,
    pub watch: Arc<dyn Watch>,
}

/// A bake done, its pack still to be finished where the shell keeps it.
pub(crate) struct Baked {
    pub writer: PackWriter,
    pub scene: String,
    /// The poses baked, the first frame's first.
    pub poses: Vec<tuile_tape::Frame>,
    /// What each frame converged on, the first frame's first.
    pub selections: Vec<u64>,
}

/// Bakes `order`'s frames from `shots` into the pack `open` opens, for a
/// scene and a render origin.
///
/// The pack is the one writing each frame in turn writes, byte for byte,
/// whoever works and in whatever order it is done.
pub(crate) async fn bake<O>(
    shots: &mut dyn Shots,
    order: Order,
    open: O,
    crew: Crew,
) -> Result<Baked, String>
where
    O: FnMut(String, [f64; 3]) -> Result<PackWriter, String> + Send + 'static,
{
    let order = Arc::new(order.checked()?);
    let mut selecting = Selecting::new(Arc::clone(&order));
    let mut behind = Behind::new(InOrder::new(order, open), crew);
    let selected = select(shots, &mut selecting, &mut behind).await;
    // Waited for even when a frame failed: nothing of the bake is still at
    // work, or holds the pack's storage, once it has returned.
    let written = behind.written().await;
    selected?;
    let mut writer = written?.ok_or("no frame was baked")?;
    let scene = selecting.scene();
    writer.set_scene_digest(scene.clone());
    Ok(Baked {
        writer,
        scene,
        poses: selecting.poses,
        selections: selecting.selections,
    })
}

/// Every frame in its order, each handed on once it has converged.
async fn select<O>(
    shots: &mut dyn Shots,
    selecting: &mut Selecting,
    behind: &mut Behind<O>,
) -> Result<(), String>
where
    O: FnMut(String, [f64; 3]) -> Result<PackWriter, String> + Send + 'static,
{
    let order = Arc::clone(&selecting.order);
    for number in order.first..=order.last {
        let converged = behind.beside(converged(shots, &order, number)).await;
        let (pose, frame) = converged.map_err(|e| format!("frame {number}: {e}"))?;
        let to_ready = selecting.took(number, pose, frame, shots.took());
        // The writer stopped, and says why itself.
        if !behind.room(number).await {
            return Ok(());
        }
        behind.make(to_ready);
    }
    Ok(())
}

/// Frame `number`: its pose, the frames after it announced, and what it
/// converges on.
async fn converged(
    shots: &mut dyn Shots,
    order: &Order,
    number: u32,
) -> Result<(tuile_tape::Frame, Frame), String> {
    let pose = shots.pose(number).await?;
    let (index, frames) = ((number - order.first) as usize, order.frames());
    if let Some(coming) = coming(shots.frames_ahead(), index, frames) {
        announce(shots, order, coming)?;
    }
    let views = frame_views(&pose, order.viewport, shots.sun(number));
    Ok((pose, shots.converge(views).await?))
}

/// Announces the frames at `coming` in the bake's sequence, every other one:
/// a frame's tiles are its neighbours'.
fn announce(shots: &mut dyn Shots, order: &Order, coming: Range<usize>) -> Result<(), String> {
    let at = |i: usize| order.first + i as u32;
    let poses = shots.ahead(at(coming.start)..at(coming.end));
    let views = poses
        .iter()
        .enumerate()
        .step_by(2)
        .flat_map(|(i, pose)| frame_views(pose, order.viewport, shots.sun(at(coming.start + i))))
        .collect();
    shots.announce(views)
}

/// What a write came to: the pack given back, and whether a frame was
/// written into it.
type Written<O> = (Box<InOrder<O>>, Result<bool, String>);

/// The pack, or the write that has it.
enum Pack<O> {
    Here(Box<InOrder<O>>),
    Writing(oneshot::Receiver<Written<O>>),
    /// Whoever had it went away.
    Lost,
}

/// What goes on behind the frame being converged: frames being made ready,
/// and written.
struct Behind<O> {
    crew: Crew,
    readying: FuturesUnordered<oneshot::Receiver<Ready>>,
    /// Made ready while the pack was being written.
    arrived: Vec<Ready>,
    pack: Pack<O>,
    /// Frames converged and not yet written.
    unwritten: usize,
    failed: Option<String>,
}

impl<O> Behind<O>
where
    O: FnMut(String, [f64; 3]) -> Result<PackWriter, String> + Send + 'static,
{
    fn new(pack: InOrder<O>, crew: Crew) -> Self {
        Self {
            crew,
            readying: FuturesUnordered::new(),
            arrived: Vec::new(),
            pack: Pack::Here(Box::new(pack)),
            unwritten: 0,
            failed: None,
        }
    }

    /// Hands a converged frame over to be made ready.
    fn make(&mut self, to_ready: ToReady) {
        self.unwritten += 1;
        let made = submitted(&*self.crew.work, move || to_ready.make());
        self.readying.push(made);
    }

    /// `front`'s value, what is behind going on meanwhile.
    async fn beside<T>(&mut self, front: impl std::future::Future<Output = T>) -> T {
        let mut front = std::pin::pin!(front);
        std::future::poll_fn(|cx| {
            self.advance(cx);
            front.as_mut().poll(cx)
        })
        .await
    }

    /// Waits until one more frame may be handed over; `false` when nothing
    /// more will be written.
    async fn room(&mut self, number: u32) -> bool {
        self.until(At::WriteSlot, format!("frame {number}"), |b| {
            b.unwritten < WRITE_LEAD
        })
        .await;
        self.failed.is_none()
    }

    /// The pack, every frame handed over being written.
    async fn written(mut self) -> Result<Option<PackWriter>, String> {
        let left = format!("{} frames", self.unwritten);
        self.until(At::WriterJoin, left, |b| b.unwritten == 0).await;
        // A write stopped by another failure is still waited for.
        while matches!(self.pack, Pack::Writing(_)) || !self.readying.is_empty() {
            self.once_moved().await;
        }
        match (self.failed, self.pack) {
            (Some(failed), _) => Err(failed),
            (None, Pack::Here(pack)) => pack.done(),
            (None, _) => Err(LOST.into()),
        }
    }

    /// Goes on until `enough`, or until nothing more will be written.
    async fn until(&mut self, at: At, detail: String, enough: impl Fn(&Self) -> bool) {
        let watch = Arc::clone(&self.crew.watch);
        watch.at(at);
        let _waiting = watch.waits(at.site(), detail);
        std::future::poll_fn(|cx| {
            self.advance(cx);
            match enough(self) || self.failed.is_some() {
                true => Poll::Ready(()),
                false => Poll::Pending,
            }
        })
        .await;
        watch.at(At::Idle);
    }

    /// Waits for whatever is still at work, once.
    async fn once_moved(&mut self) {
        std::future::poll_fn(|cx| match self.advance(cx) {
            true => Poll::Ready(()),
            false => Poll::Pending,
        })
        .await;
    }

    /// Takes in what is done and hands over what can be: whether anything
    /// moved. Everything still at work wakes `cx`.
    fn advance(&mut self, cx: &mut Context<'_>) -> bool {
        let mut moved = false;
        while self.take_ready(cx) || self.turn_pack(cx) {
            moved = true;
        }
        moved
    }

    /// Takes in one frame made ready, if one is.
    fn take_ready(&mut self, cx: &mut Context<'_>) -> bool {
        match self.readying.poll_next_unpin(cx) {
            Poll::Ready(Some(Ok(ready))) => self.arrived.push(ready),
            Poll::Ready(Some(Err(_))) => {
                self.fail("a frame being made ready for the pack went away".into())
            }
            Poll::Ready(None) | Poll::Pending => return false,
        }
        true
    }

    /// Takes the pack back from a write that ended, or hands it to one if
    /// its next frame is there.
    fn turn_pack(&mut self, cx: &mut Context<'_>) -> bool {
        match std::mem::replace(&mut self.pack, Pack::Lost) {
            Pack::Here(mut pack) => {
                self.arrived.drain(..).for_each(|ready| pack.take(ready));
                let goes_on = self.failed.is_none() && pack.has_next();
                self.pack = match goes_on {
                    true => Pack::Writing(self.write(pack)),
                    false => Pack::Here(pack),
                };
                goes_on
            }
            Pack::Writing(mut write) => match write.poll_unpin(cx) {
                Poll::Ready(Ok((pack, written))) => {
                    self.pack = Pack::Here(pack);
                    match written {
                        Ok(wrote) => self.unwritten -= usize::from(wrote),
                        Err(e) => self.fail(e),
                    }
                    true
                }
                Poll::Ready(Err(_)) => {
                    self.fail(LOST.into());
                    true
                }
                Poll::Pending => {
                    self.pack = Pack::Writing(write);
                    false
                }
            },
            Pack::Lost => false,
        }
    }

    /// Hands `pack` over for its next frame to be written.
    fn write(&self, mut pack: Box<InOrder<O>>) -> oneshot::Receiver<Written<O>> {
        let watch = Arc::clone(&self.crew.watch);
        submitted(&*self.crew.work, move || {
            watch.at(At::Writing);
            let written = pack.write_next();
            watch.at(At::Written);
            (pack, written)
        })
    }

    /// The first failure is the one said.
    fn fail(&mut self, why: String) {
        self.failed.get_or_insert(why);
    }
}

const LOST: &str = "the pack went away while a frame was being written into it";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stages::{PackContent, PackedMirror, SceneName};
    use crate::watch::Silent;
    use std::future::Future;
    use std::sync::Mutex;
    use tuile_core::offload::Job;

    /// Jobs kept until told to run, the last handed over first: the least
    /// orderly crew there is. `most` is the most it ever kept.
    #[derive(Default)]
    struct Late {
        jobs: Mutex<Vec<Job>>,
        most: Mutex<usize>,
    }

    impl Offload for Late {
        fn submit(&self, job: Job) {
            let mut jobs = self.jobs.lock().expect("jobs");
            jobs.push(job);
            let mut most = self.most.lock().expect("most");
            *most = jobs.len().max(*most);
        }
    }

    impl Late {
        fn run_last(&self) -> bool {
            let job = self.jobs.lock().expect("jobs").pop();
            job.map(|job| job()).is_some()
        }
    }

    /// Frames of no tile, from poses along a line; one of them may fail.
    struct Empty {
        fails_at: Option<u32>,
        converged: Arc<Mutex<u32>>,
        at: u32,
    }

    #[async_trait(?Send)]
    impl Shots for Empty {
        async fn pose(&mut self, number: u32) -> Result<tuile_tape::Frame, String> {
            self.at = number;
            Ok(tuile_tape::Frame {
                position: [7.0e6, f64::from(number), 0.0],
                direction: [-1.0, 0.0, 0.0],
                up: [0.0, 0.0, 1.0],
                fovy: 0.8,
            })
        }
        fn ahead(&mut self, _: Range<u32>) -> Vec<tuile_tape::Frame> {
            Vec::new()
        }
        fn sun(&mut self, _: u32) -> Option<glam::DVec3> {
            None
        }
        fn frames_ahead(&self) -> usize {
            8
        }
        fn announce(&mut self, _: Vec<ViewStateParams>) -> Result<(), String> {
            Ok(())
        }
        async fn converge(&mut self, _: Vec<ViewStateParams>) -> Result<Frame, String> {
            if self.fails_at == Some(self.at) {
                return Err("no such ground".into());
            }
            *self.converged.lock().expect("count") += 1;
            let memo = Arc::new(crate::tile::TextureMemo::new(1 << 20));
            Ok(Frame::with_memo("t", Vec::new(), memo))
        }
        fn took(&self) -> Took {
            Took::default()
        }
    }

    fn order(last: u32) -> Order {
        Order {
            first: 1,
            last,
            viewport: (64.0, 36.0),
            scene: SceneName::Given("scene".into()),
            culling: "full".into(),
            content: PackContent {
                content: tuile_pack::Content::References,
                ..PackContent::embedded()
            },
            packed: PackedMirror::new(),
        }
    }

    fn open(scene: String, origin: [f64; 3]) -> Result<PackWriter, String> {
        let spill = Box::new(tuile_pack::NoPayload);
        Ok(PackWriter::with_spill(scene, origin, spill))
    }

    fn bytes(baked: Baked) -> Vec<u8> {
        let mut out = Vec::new();
        baked.writer.finish_into(&mut out).expect("finished");
        out
    }

    /// Polls `bake` with `late` running one job whenever it waits; how many
    /// frames had converged at each wait is held to the bound.
    fn driven(late: &Arc<Late>, shots: &mut Empty, frames: u32) -> Result<Baked, String> {
        let crew = Crew {
            work: Arc::clone(late) as Arc<dyn Offload>,
            watch: Arc::new(Silent),
        };
        let mut bake = std::pin::pin!(bake(shots, order(frames), open, crew));
        let mut cx = Context::from_waker(futures_util::task::noop_waker_ref());
        loop {
            match bake.as_mut().poll(&mut cx) {
                Poll::Ready(baked) => return baked,
                Poll::Pending => assert!(late.run_last(), "waits with nothing at work"),
            }
        }
    }

    fn empty(fails_at: Option<u32>) -> Empty {
        Empty {
            fails_at,
            converged: Arc::default(),
            at: 0,
        }
    }

    /// Whoever works, and in whatever order: the same pack. And never more
    /// than the lead's frames are held, however long the film.
    #[test]
    fn a_crew_that_works_backwards_bakes_the_same_pack_within_the_lead() {
        let crew = Crew {
            work: tuile_core::offload::inline(),
            watch: Arc::new(Silent),
        };
        let mut shots = empty(None);
        let at_once = bake(&mut shots, order(40), open, crew).now_or_never();
        let at_once = at_once.expect("nothing to wait for").expect("baked");
        assert_eq!(at_once.selections.len(), 40);

        let late = Arc::new(Late::default());
        let baked = driven(&late, &mut empty(None), 40).expect("baked");
        assert_eq!(baked.scene, at_once.scene);
        assert!(bytes(baked) == bytes(at_once), "the packs differ");
        let most = *late.most.lock().expect("most");
        assert_eq!(most, WRITE_LEAD, "frames held beyond the lead");
    }

    /// A frame that fails ends the bake by its number, with nothing of the
    /// bake left at work.
    #[test]
    fn a_frame_that_fails_is_named_and_leaves_nothing_at_work() {
        let late = Arc::new(Late::default());
        let mut shots = empty(Some(5));
        let converged = Arc::clone(&shots.converged);
        let failed = driven(&late, &mut shots, 40).err();
        assert_eq!(failed.as_deref(), Some("frame 5: no such ground"));
        assert_eq!(*converged.lock().expect("count"), 4);
        assert!(!late.run_last(), "work was left behind");
    }

    /// A pack that cannot be opened stops the bake there, and its reason is
    /// the bake's.
    #[test]
    fn a_pack_that_cannot_be_opened_is_the_bake_s_failure() {
        let crew = Crew {
            work: tuile_core::offload::inline(),
            watch: Arc::new(Silent),
        };
        let mut shots = empty(None);
        let refused = |_: String, _: [f64; 3]| Err("no room for it".to_string());
        let baked = bake(&mut shots, order(40), refused, crew).now_or_never();
        let failed = baked.expect("nothing to wait for").err();
        assert_eq!(failed.as_deref(), Some("no room for it"));
        assert!(
            *shots.converged.lock().expect("count") <= 2,
            "the bake went on converging frames nobody will write"
        );
    }
}
