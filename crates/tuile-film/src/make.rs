// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A film made from its lanes: each pack baked, then its parts rendered, on
//! a machine, on a farm and in a page.
//!
//! A part that finds its pack out of date ([`Retry::Baked`]) has the pack
//! baked again and is rendered from it, once.
//!
//! What bakes and what renders are the platform's ([`Bakes`], [`Renders`]):
//! a thread and a file, a worker and bytes. So are the clock, the time a
//! step may take and where things are kept. What is here is the rule they
//! share: a part is rendered from its own pack, a step that failed is asked
//! again so many times, a part that never ended well is named, and the
//! others are made all the same.
//!
//! Nothing here reads a file, a clock or the environment, spawns a task or
//! asks a runtime for anything: dropping the stream drops what is under way.

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;

use async_trait::async_trait;
use futures_util::{stream, Stream, StreamExt};

use crate::parts::{Lane, Stretch};

/// Why a step did not end well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    pub why: String,
    pub retry: Retry,
}

/// What could make a step that failed end otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retry {
    /// Trying again.
    Same,
    /// Its pack baked again: what the pack refers to has changed since. A
    /// part is given that once.
    Baked,
    /// Nothing: a part that names what is not there to be read fails the
    /// same way every time.
    Never,
}

impl Failed {
    /// A failure worth another try.
    pub fn once(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            retry: Retry::Same,
        }
    }

    /// A failure to be met again until the part's pack is baked again.
    pub fn until_baked(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            retry: Retry::Baked,
        }
    }

    /// A failure another try would only repeat.
    pub fn for_good(why: impl Into<String>) -> Self {
        Self {
            why: why.into(),
            retry: Retry::Never,
        }
    }
}

/// How a step ended that gave nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended<S> {
    /// This try failed.
    Failed(Failed),
    /// Its lane is given up, for a reason that is the platform's: it was
    /// told to stop, or cannot keep what it makes.
    Stopped(S),
}

impl<S> From<Failed> for Ended<S> {
    fn from(failed: Failed) -> Self {
        Self::Failed(failed)
    }
}

/// One try of a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Try {
    pub frames: Stretch,
    /// Which try it is: 1 the first time.
    pub number: u32,
    /// Whether a part found its pack out of date: the bake that answers it
    /// makes the pack anew, whatever is already kept, and the render after it
    /// is that part's second.
    pub renewing: bool,
}

/// What bakes a stretch of frames into a pack.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait Bakes {
    /// The pack, as the render takes it: a key in a store, or its bytes.
    type Pack;
    /// Why a lane is given up.
    type Stop;
    async fn bake(&self, asked: Try) -> Result<Self::Pack, Ended<Self::Stop>>;
}

/// What renders a stretch of frames, from its pack, to a part.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait Renders {
    type Pack;
    /// The part, as it is joined: a key in a store, or a segment's bytes.
    type Part;
    type Stop;
    async fn render(&self, asked: Try, pack: &Self::Pack) -> Result<Self::Part, Ended<Self::Stop>>;
}

/// How much is done at once, and how many times it is tried. At least one of
/// each, whatever it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Many {
    /// Lanes worked on at once.
    pub at_once: usize,
    /// Tries of a bake or a render.
    pub tries: u32,
}

/// What became of a part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made<P> {
    pub frames: Stretch,
    /// The part, or how the last try of its render, or of its pack's bake,
    /// failed: a film is not joined without it.
    pub part: Result<P, Failed>,
}

/// Makes the parts of `lanes`, [`Many::at_once`] lanes together, and gives
/// them in the film's order.
///
/// A lane does not wait for the one before it: a part made ahead of its turn
/// is held, and given when those before it have been. A lane given up is
/// said at once, before any part still held. The parts it did not make are
/// never given, nor those after them: the film has a hole, and its maker is
/// told why. The other lanes go on for as long as the stream is read.
pub fn make<'a, B, R>(
    lanes: Vec<Lane>,
    many: Many,
    bake: &'a B,
    render: &'a R,
) -> impl Stream<Item = Result<Made<R::Part>, B::Stop>> + 'a
where
    B: Bakes,
    R: Renders<Pack = B::Pack, Stop = B::Stop>,
{
    let mut turns = Turns::of(&lanes);
    stream::iter(lanes)
        .map(move |lane| one_lane(lane, many.tries, bake, render))
        .buffer_unordered(many.at_once.max(1))
        .flat_map(move |ended| stream::iter(turns.after(ended)))
}

/// One lane, its pack then its parts in order: what became of each, and of
/// the lane if it was given up.
async fn one_lane<B, R>(
    lane: Lane,
    tries: u32,
    bake: &B,
    render: &R,
) -> Vec<Result<Made<R::Part>, B::Stop>>
where
    B: Bakes,
    R: Renders<Pack = B::Pack, Stop = B::Stop>,
{
    let mut pack = match tried(tries, lane.pack, false, |asked| bake.bake(asked)).await {
        Ok(Ok(pack)) => pack,
        Ok(Err(failed)) => return without_a_pack(lane.parts, &failed),
        Err(stop) => return vec![Err(stop)],
    };
    let mut ended = Vec::with_capacity(lane.parts.len());
    for frames in lane.parts {
        let first = tried(tries, frames, false, |asked| render.render(asked, &pack)).await;
        let last = match first {
            Ok(Err(failed)) if failed.retry == Retry::Baked => {
                match tried(tries, lane.pack, true, |asked| bake.bake(asked)).await {
                    Ok(Ok(renewed)) => {
                        pack = renewed;
                        tried(tries, frames, true, |asked| render.render(asked, &pack)).await
                    }
                    Ok(Err(failed)) => Ok(Err(failed)),
                    Err(stop) => Err(stop),
                }
            }
            other => other,
        };
        match last {
            Ok(part) => ended.push(Ok(Made { frames, part })),
            Err(stop) => {
                ended.push(Err(stop));
                break;
            }
        }
    }
    ended
}

fn without_a_pack<P, S>(parts: Vec<Stretch>, failed: &Failed) -> Vec<Result<Made<P>, S>> {
    parts
        .into_iter()
        .map(|frames| {
            Ok(Made {
                frames,
                part: Err(failed.clone()),
            })
        })
        .collect()
}

/// Asks for a step until it ends well, cannot as it is asked, or has been
/// tried `tries` times: what it gave, or how it last failed.
async fn tried<T, S, F>(
    tries: u32,
    frames: Stretch,
    renewing: bool,
    mut step: impl FnMut(Try) -> F,
) -> Result<Result<T, Failed>, S>
where
    F: Future<Output = Result<T, Ended<S>>>,
{
    let mut number = 1;
    loop {
        let asked = Try {
            frames,
            number,
            renewing,
        };
        match step(asked).await {
            Ok(given) => return Ok(Ok(given)),
            Err(Ended::Stopped(stop)) => return Err(stop),
            Err(Ended::Failed(failed)) if failed.retry != Retry::Same || number >= tries => {
                return Ok(Err(failed));
            }
            Err(Ended::Failed(_)) => number += 1,
        }
    }
}

/// Whose turn it is: the parts still to give, in order, and those made ahead
/// of their turn.
struct Turns<P> {
    due: VecDeque<Stretch>,
    held: BTreeMap<Stretch, Made<P>>,
}

impl<P> Turns<P> {
    fn of(lanes: &[Lane]) -> Self {
        Self {
            due: lanes.iter().flat_map(|l| l.parts.iter().copied()).collect(),
            held: BTreeMap::new(),
        }
    }

    /// What is given once a lane has ended so.
    fn after<S>(&mut self, ended: Vec<Result<Made<P>, S>>) -> Vec<Result<Made<P>, S>> {
        let mut given = Vec::new();
        for one in ended {
            match one {
                Ok(made) => {
                    self.held.insert(made.frames, made);
                }
                Err(stop) => given.push(Err(stop)),
            }
        }
        while let Some(made) = self.due.front().and_then(|next| self.held.remove(next)) {
            self.due.pop_front();
            given.push(Ok(made));
        }
        given
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    /// Ends after being polled so many times again: work that waits, with no
    /// clock.
    async fn turns(count: u32) {
        for _ in 0..count {
            let mut waited = false;
            std::future::poll_fn(|context| {
                if std::mem::replace(&mut waited, true) {
                    return std::task::Poll::Ready(());
                }
                context.waker().wake_by_ref();
                std::task::Poll::Pending
            })
            .await;
        }
    }

    type Says = fn(Try) -> Result<(), Ended<&'static str>>;

    /// A platform that gives a pack and a part named by their frames, says
    /// what it was asked, and can be told to end otherwise.
    struct Told {
        asked: Mutex<Vec<String>>,
        bakes: Says,
        renders: Says,
        /// Polls a bake takes.
        slow: fn(Stretch) -> u32,
        baking: AtomicUsize,
        most: AtomicUsize,
    }

    impl Told {
        fn new() -> Self {
            Self {
                asked: Mutex::new(Vec::new()),
                bakes: |_| Ok(()),
                renders: |_| Ok(()),
                slow: |_| 0,
                baking: AtomicUsize::new(0),
                most: AtomicUsize::new(0),
            }
        }

        fn asked(&self) -> Vec<String> {
            self.asked.lock().expect("lock").clone()
        }

        fn say(&self, line: String) {
            self.asked.lock().expect("lock").push(line);
        }
    }

    #[async_trait]
    impl Bakes for Told {
        type Pack = Stretch;
        type Stop = &'static str;
        async fn bake(&self, asked: Try) -> Result<Stretch, Ended<&'static str>> {
            let now = self.baking.fetch_add(1, Ordering::Relaxed) + 1;
            self.most.fetch_max(now, Ordering::Relaxed);
            turns((self.slow)(asked.frames)).await;
            self.baking.fetch_sub(1, Ordering::Relaxed);
            self.say(format!("bake {} #{}", asked.frames, asked.number));
            (self.bakes)(asked).map(|()| asked.frames)
        }
    }

    #[async_trait]
    impl Renders for Told {
        type Pack = Stretch;
        type Part = String;
        type Stop = &'static str;
        async fn render(&self, asked: Try, pack: &Stretch) -> Result<String, Ended<&'static str>> {
            let part = format!("{} of {pack}", asked.frames);
            self.say(format!("render {part} #{}", asked.number));
            (self.renders)(asked).map(|()| part)
        }
    }

    /// Packs of 30 frames, parts of 10.
    fn film(frames: u32) -> Vec<Lane> {
        crate::parts::lanes(
            Stretch {
                first: 1,
                last: frames,
            },
            30,
            10,
        )
        .expect("lanes")
    }

    fn made(told: &Told, frames: u32, many: Many) -> Vec<Result<Made<String>, &'static str>> {
        futures_executor::block_on(make(film(frames), many, told, told).collect())
    }

    const ONE: Many = Many {
        at_once: 1,
        tries: 3,
    };

    /// The first frame of each part given, or why its lane was given up.
    fn firsts(made: &[Result<Made<String>, &'static str>]) -> Vec<Result<u32, &'static str>> {
        made.iter()
            .map(|one| one.as_ref().map(|m| m.frames.first).map_err(|stop| *stop))
            .collect()
    }

    #[test]
    fn every_part_is_rendered_once_from_its_own_pack() {
        let told = Told::new();
        let parts: Vec<String> = made(&told, 50, ONE)
            .into_iter()
            .map(|one| one.expect("no stop").part.expect("made"))
            .collect();
        assert_eq!(
            parts,
            [
                "1-10 of 1-30",
                "11-20 of 1-30",
                "21-30 of 1-30",
                "31-40 of 31-50",
                "41-50 of 31-50"
            ]
        );
        assert_eq!(
            told.asked(),
            [
                "bake 1-30 #1",
                "render 1-10 of 1-30 #1",
                "render 11-20 of 1-30 #1",
                "render 21-30 of 1-30 #1",
                "bake 31-50 #1",
                "render 31-40 of 31-50 #1",
                "render 41-50 of 31-50 #1"
            ]
        );
    }

    #[test]
    fn lanes_run_together_up_to_the_bound_and_the_parts_come_in_order() {
        // The first pack is the slowest: the others are made before it.
        let told = Told {
            slow: |frames| 200 - frames.first,
            ..Told::new()
        };
        let many = Many { at_once: 3, ..ONE };
        let given = made(&told, 150, many);
        assert_eq!(told.most.load(Ordering::Relaxed), 3);
        assert!(told.asked()[0] != "bake 1-30 #1", "{:?}", told.asked());
        let order: Vec<Result<u32, &str>> = (0..15).map(|part| Ok(1 + 10 * part)).collect();
        assert_eq!(firsts(&given), order);

        // No lane at once is one.
        let told = Told::new();
        let none = Many {
            at_once: 0,
            tries: 0,
        };
        assert_eq!(made(&told, 60, none).len(), 6);
        assert_eq!(told.most.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_step_is_tried_again_while_it_can_end_otherwise() {
        let told = Told {
            // The first part ends well at its third try, the second never
            // does, the third cannot.
            renders: |asked| match (asked.frames.first, asked.number) {
                (1, 3) => Ok(()),
                (21, _) => Err(Failed::for_good("not there").into()),
                _ => Err(Failed::once("not yet").into()),
            },
            ..Told::new()
        };
        let given = made(&told, 30, ONE);
        let parts: Vec<_> = given
            .into_iter()
            .map(|one| one.expect("no stop").part)
            .collect();
        assert_eq!(
            parts,
            [
                Ok("1-10 of 1-30".to_string()),
                Err(Failed::once("not yet")),
                Err(Failed::for_good("not there"))
            ]
        );
        let tries = |part: &str| {
            let asked = format!("render {part}");
            told.asked()
                .iter()
                .filter(|a| a.starts_with(&asked))
                .count()
        };
        assert_eq!((tries("1-10"), tries("11-20"), tries("21-30")), (3, 3, 1));
    }

    #[test]
    fn a_part_whose_pack_has_aged_has_it_baked_again_once() {
        // The second part meets an old pack once, the third every time.
        let told = Told {
            renders: |asked| match (asked.frames.first, asked.renewing) {
                (11, false) | (21, _) => Err(Failed::until_baked("renewed").into()),
                _ => Ok(()),
            },
            ..Told::new()
        };
        let parts: Vec<_> = made(&told, 30, ONE)
            .into_iter()
            .map(|one| one.expect("no stop").part.is_ok())
            .collect();
        assert_eq!(parts, [true, true, false]);
        assert_eq!(
            told.asked(),
            [
                "bake 1-30 #1",
                "render 1-10 of 1-30 #1",
                "render 11-20 of 1-30 #1",
                "bake 1-30 #1",
                "render 11-20 of 1-30 #1",
                "render 21-30 of 1-30 #1",
                "bake 1-30 #1",
                "render 21-30 of 1-30 #1"
            ]
        );
    }

    #[test]
    fn a_pack_never_baked_leaves_its_parts_missing_and_the_others_made() {
        let told = Told {
            bakes: |asked| match asked.frames.first {
                1 => Err(Failed::once("the source went away").into()),
                _ => Ok(()),
            },
            ..Told::new()
        };
        let given = made(&told, 60, ONE);
        let whole: Vec<bool> = given
            .iter()
            .map(|one| one.as_ref().is_ok_and(|m| m.part.is_ok()))
            .collect();
        assert_eq!(whole, [false, false, false, true, true, true]);
        let asked = told.asked();
        assert_eq!(asked[..3], ["bake 1-30 #1", "bake 1-30 #2", "bake 1-30 #3"]);
        assert!(!asked.iter().any(|a| a.contains("of 1-30")), "{asked:?}");
    }

    #[test]
    fn a_lane_given_up_is_said_once_and_no_part_after_its_hole_is_given() {
        let told = Told {
            renders: |asked| match asked.frames.first {
                11 => Err(Ended::Stopped("told to stop")),
                _ => Ok(()),
            },
            ..Told::new()
        };
        let given = made(&told, 60, ONE);
        assert_eq!(firsts(&given), [Err("told to stop"), Ok(1)]);
        // Not tried again, nothing more of its lane, and the next lane made.
        assert_eq!(
            told.asked()[..4],
            [
                "bake 1-30 #1",
                "render 1-10 of 1-30 #1",
                "render 11-20 of 1-30 #1",
                "bake 31-60 #1"
            ]
        );
    }

    #[test]
    fn nothing_is_begun_that_is_not_read() {
        let told = Told::new();
        let mut parts = std::pin::pin!(make(film(90), ONE, &told, &told));
        let first = futures_executor::block_on(parts.next());
        assert_eq!(first.and_then(Result::ok).map(|m| m.frames.first), Some(1));
        assert!(
            !told.asked().iter().any(|a| a.contains("61-90")),
            "{:?}",
            told.asked()
        );
    }
}
