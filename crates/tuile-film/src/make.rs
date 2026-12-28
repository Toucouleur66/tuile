// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A film made from its chunks: what every chunk needs made once, each
//! chunk's pack baked, then its parts rendered from it — on a machine, on a
//! farm and in a page.
//!
//! ```text
//! shared   [ what every chunk reads ]────────────┐ before the first render
//! chunk 1  [ bake ]──[ render ][ render ]        │
//! chunk 2     [ bake ]──────[ render ][ render ] │ each chunk on its own:
//! chunk 3        [ bake ]──────────[ render ]    │ a render begins once its
//!          ≤ Many::bakes at once  ≤ Many::renders  own pack is baked
//! ```
//!
//! The steps are one trait, [`Steps`]: what makes the film-wide inputs, what
//! bakes a chunk's pack, what renders a part from it. Whoever drives them —
//! this module in a process, or a workflow engine — drives the same three.
//!
//! **Each step is a unit.** Bakes run beside each other, up to
//! [`Many::bakes`]; renders beside each other, up to [`Many::renders`] (the
//! cards there are). A chunk does not wait for the one before it: its
//! renders begin as soon as its own pack is there and a render is free.
//!
//! **A step that failed is asked again** ([`Retry::Same`], up to
//! [`Many::tries`]). **Recovery goes back, not round:** a part that finds its
//! pack out of date ([`Retry::Baked`]) has that pack baked anew and is
//! rendered from it — up to [`Many::recoveries`] times, the parts that met it
//! meanwhile waiting on the same bake. A step that cannot end otherwise
//! ([`Retry::Never`]) fails its part at once.
//!
//! What bakes and what renders are the platform's: a thread and a file, a
//! process, a remote job and a bucket, a worker and bytes. So are the clock,
//! the time a step may take and where things are kept — a step whose output
//! is already kept returns without making it again. What is here is the
//! rule they share: a part is rendered from its own pack, a part that never
//! ended well is named, and the others are made all the same.
//!
//! Nothing here reads a file, a clock or the environment, spawns a task or
//! asks a runtime for anything: dropping the stream drops what is under way,
//! and nothing is begun that is not read.

use std::collections::{BTreeMap, VecDeque};
use std::future::Future;

use async_trait::async_trait;
use futures_util::stream::FuturesUnordered;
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
    /// Its pack baked again: what the pack refers to has changed since, or
    /// it does not hold all the render reads.
    Baked,
    /// Nothing: a part that names what is not there to be read fails the
    /// same way every time.
    Never,
}

impl Retry {
    /// Its name, as a failure is written down to be read elsewhere.
    pub fn name(self) -> &'static str {
        match self {
            Retry::Same => "same",
            Retry::Baked => "baked",
            Retry::Never => "never",
        }
    }

    /// The failure [`Retry::name`] wrote.
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "same" => Some(Retry::Same),
            "baked" => Some(Retry::Baked),
            "never" => Some(Retry::Never),
            _ => None,
        }
    }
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
    /// Its chunk is given up, for a reason that is the platform's: it was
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
    /// The frames it is for: a pack's, a part's, or for what every chunk
    /// needs, the whole film's.
    pub frames: Stretch,
    /// Which try it is: 1 the first time.
    pub number: u32,
    /// Whether a part found its pack out of date: the bake that answers it
    /// makes the pack anew, whatever is already kept, and the render after it
    /// is that part's recovery.
    pub renewing: bool,
}

/// The steps a film is made of: what every chunk needs, a chunk's pack, a
/// part rendered from it.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait Steps {
    /// The pack, as the render takes it: a key in a store, or its bytes.
    type Pack: Clone;
    /// The part, as it is joined: a key in a store, or a segment's bytes.
    type Part;
    /// Why a chunk is given up.
    type Stop;
    /// Makes what every chunk reads and no chunk makes — the inputs the
    /// whole film shares. Asked once, before the first render; `asked`
    /// holds the film's frames.
    async fn shared(&self, asked: Try) -> Result<(), Ended<Self::Stop>>;
    /// Bakes a chunk's frames into its pack.
    async fn bake(&self, asked: Try) -> Result<Self::Pack, Ended<Self::Stop>>;
    /// Renders a part's frames from its chunk's pack.
    async fn render(&self, asked: Try, pack: &Self::Pack) -> Result<Self::Part, Ended<Self::Stop>>;
}

/// How much is done at once, how many times a step is tried and a part
/// recovered. At least one bake, one render and one try, whatever it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Many {
    /// Bakes at once.
    pub bakes: usize,
    /// Renders at once: the cards there are to render on.
    pub renders: usize,
    /// Tries of a step.
    pub tries: u32,
    /// Times a part may have its pack baked anew ([`Retry::Baked`]).
    pub recoveries: u32,
}

/// What became of a part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made<P> {
    pub frames: Stretch,
    /// The part, or how the last try of its render, of its pack's bake or of
    /// the film's shared inputs failed: a film is not joined without it.
    pub part: Result<P, Failed>,
}

/// Makes the parts of `lanes` — a lane is a chunk: its pack and its parts —
/// and gives them in the film's order.
///
/// A part made ahead of its turn is held, and given when those before it
/// have been. A chunk given up is said at once, before any part still held;
/// the parts it did not make are never given, nor those after them: the
/// film has a hole, and its maker is told why. The other chunks go on for as
/// long as the stream is read.
pub fn make<'a, S>(
    lanes: Vec<Lane>,
    many: Many,
    steps: &'a S,
) -> impl Stream<Item = Result<Made<S::Part>, S::Stop>> + 'a
where
    S: Steps,
    S::Pack: 'a,
    S::Part: 'a,
    S::Stop: 'a,
{
    let schedule: Schedule<S::Pack, S::Part> = Schedule::of(lanes, many);
    let running = FuturesUnordered::new();
    stream::unfold(
        (schedule, running),
        move |(mut schedule, mut running)| async move {
            loop {
                for unit in schedule.begin() {
                    running.push(step(steps, unit, many.tries));
                }
                let event = running.next().await?;
                let given = schedule.on(event);
                if !given.is_empty() {
                    return Some((given, (schedule, running)));
                }
            }
        },
    )
    .flat_map(stream::iter)
}

/// What a step gave, how its last try failed, or why its chunk is given up.
type Outcome<T, S> = Result<Result<T, Failed>, S>;

/// A step to begin.
enum Unit<P> {
    Shared {
        frames: Stretch,
    },
    Bake {
        lane: usize,
        frames: Stretch,
        renewing: bool,
    },
    Render {
        lane: usize,
        frames: Stretch,
        pack: P,
        renewing: bool,
        recovered: u32,
    },
}

/// A step that ended.
enum Event<P, T, S> {
    Shared(Outcome<(), S>),
    Baked {
        lane: usize,
        renewing: bool,
        pack: Outcome<P, S>,
    },
    Rendered {
        lane: usize,
        frames: Stretch,
        recovered: u32,
        part: Outcome<T, S>,
    },
}

/// Runs one step, tried as many times as it may be.
async fn step<S: Steps>(
    steps: &S,
    unit: Unit<S::Pack>,
    tries: u32,
) -> Event<S::Pack, S::Part, S::Stop> {
    match unit {
        Unit::Shared { frames } => {
            Event::Shared(tried(tries, frames, false, |asked| steps.shared(asked)).await)
        }
        Unit::Bake {
            lane,
            frames,
            renewing,
        } => Event::Baked {
            lane,
            renewing,
            pack: tried(tries, frames, renewing, |asked| steps.bake(asked)).await,
        },
        Unit::Render {
            lane,
            frames,
            pack,
            renewing,
            recovered,
        } => Event::Rendered {
            lane,
            frames,
            recovered,
            part: tried(tries, frames, renewing, |asked| steps.render(asked, &pack)).await,
        },
    }
}

/// Asks for a step until it ends well, cannot as it is asked, or has been
/// tried `tries` times: what it gave, or how it last failed.
async fn tried<T, S, F>(
    tries: u32,
    frames: Stretch,
    renewing: bool,
    mut step: impl FnMut(Try) -> F,
) -> Outcome<T, S>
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

/// Where the film's shared inputs are.
enum Shared {
    /// Not asked for yet.
    Waiting,
    Making,
    Made,
    /// Their last try failed: every part fails with it.
    Failed(Failed),
    /// The film is given up.
    GivenUp,
}

/// What is under way, what waits, and whose turn it is to be given.
struct Schedule<P, T> {
    lanes: Vec<Lane>,
    many: Many,
    shared: Shared,
    /// The next chunk whose pack is to be baked.
    next_bake: usize,
    /// Chunks whose pack is to be baked anew, in the order a part asked.
    renews: VecDeque<usize>,
    /// The parts waiting on their chunk's pack baked anew, and how many
    /// times each has been recovered once it is.
    recovering: BTreeMap<usize, Vec<(Stretch, u32)>>,
    /// Parts whose pack is there, the film's first frames first: the chunk,
    /// whether its pack was baked anew, and its recoveries.
    ready: BTreeMap<Stretch, (usize, bool, u32)>,
    packs: Vec<Option<P>>,
    given_up: Vec<bool>,
    baking: usize,
    rendering: usize,
    turns: Turns<T>,
}

impl<P: Clone, T> Schedule<P, T> {
    fn of(lanes: Vec<Lane>, many: Many) -> Self {
        Self {
            turns: Turns::of(&lanes),
            packs: lanes.iter().map(|_| None).collect(),
            given_up: vec![false; lanes.len()],
            lanes,
            many,
            shared: Shared::Waiting,
            next_bake: 0,
            renews: VecDeque::new(),
            recovering: BTreeMap::new(),
            ready: BTreeMap::new(),
            baking: 0,
            rendering: 0,
        }
    }

    /// The film's frames: from its first chunk's first to its last's last.
    fn whole(&self) -> Option<Stretch> {
        Some(Stretch {
            first: self.lanes.first()?.pack.first,
            last: self.lanes.last()?.pack.last,
        })
    }

    /// The steps that may begin now.
    fn begin(&mut self) -> Vec<Unit<P>> {
        let mut units = Vec::new();
        if matches!(self.shared, Shared::Waiting) {
            match self.whole() {
                Some(frames) => {
                    self.shared = Shared::Making;
                    units.push(Unit::Shared { frames });
                }
                None => self.shared = Shared::Made,
            }
        }
        while self.baking < self.many.bakes.max(1) {
            let (lane, renewing) = if let Some(lane) = self.renews.pop_front() {
                (lane, true)
            } else if self.next_bake < self.lanes.len() {
                self.next_bake += 1;
                (self.next_bake - 1, false)
            } else {
                break;
            };
            if self.given_up[lane] {
                continue;
            }
            self.baking += 1;
            units.push(Unit::Bake {
                lane,
                frames: self.lanes[lane].pack,
                renewing,
            });
        }
        if !matches!(self.shared, Shared::Made) {
            return units;
        }
        while self.rendering < self.many.renders.max(1) {
            let Some((frames, (lane, renewing, recovered))) = self.ready.pop_first() else {
                break;
            };
            let Some(pack) = self.packs[lane].clone() else {
                continue;
            };
            if self.given_up[lane] {
                continue;
            }
            self.rendering += 1;
            units.push(Unit::Render {
                lane,
                frames,
                pack,
                renewing,
                recovered,
            });
        }
        units
    }

    /// What is given once a step has ended so.
    fn on<S>(&mut self, event: Event<P, T, S>) -> Vec<Result<Made<T>, S>> {
        let mut ended = Vec::new();
        match event {
            Event::Shared(Ok(Ok(()))) => self.shared = Shared::Made,
            Event::Shared(Ok(Err(failed))) => {
                for frames in std::mem::take(&mut self.ready).into_keys() {
                    ended.push(Ok(Made {
                        frames,
                        part: Err(failed.clone()),
                    }));
                }
                self.shared = Shared::Failed(failed);
            }
            Event::Shared(Err(stop)) => {
                ended.push(Err(stop));
                self.shared = Shared::GivenUp;
                for lane in 0..self.lanes.len() {
                    self.give_up(lane);
                }
            }
            Event::Baked {
                lane,
                renewing,
                pack,
            } => {
                self.baking -= 1;
                let parts: Vec<(Stretch, u32)> = match renewing {
                    true => self.recovering.remove(&lane).unwrap_or_default(),
                    false => self.lanes[lane].parts.iter().map(|p| (*p, 0)).collect(),
                };
                match pack {
                    Ok(Ok(pack)) => {
                        self.packs[lane] = Some(pack);
                        for (frames, recovered) in parts {
                            self.queue_render(lane, frames, renewing, recovered, &mut ended);
                        }
                    }
                    Ok(Err(failed)) => {
                        for (frames, _) in parts {
                            ended.push(Ok(Made {
                                frames,
                                part: Err(failed.clone()),
                            }));
                        }
                    }
                    Err(stop) => {
                        ended.push(Err(stop));
                        self.give_up(lane);
                    }
                }
            }
            Event::Rendered {
                lane,
                frames,
                recovered,
                part,
            } => {
                self.rendering -= 1;
                match part {
                    Ok(Err(failed))
                        if failed.retry == Retry::Baked && recovered < self.many.recoveries =>
                    {
                        let waiting = self.recovering.entry(lane).or_default();
                        // One bake anew answers every part that met the old pack
                        // before it ended.
                        if waiting.is_empty() {
                            self.renews.push_back(lane);
                        }
                        waiting.push((frames, recovered + 1));
                    }
                    Ok(part) => ended.push(Ok(Made { frames, part })),
                    Err(stop) => {
                        ended.push(Err(stop));
                        self.give_up(lane);
                    }
                }
            }
        }
        self.turns.after(ended)
    }

    /// A part whose pack is there: rendered when its turn comes, unless the
    /// film's shared inputs failed.
    fn queue_render<S>(
        &mut self,
        lane: usize,
        frames: Stretch,
        renewing: bool,
        recovered: u32,
        ended: &mut Vec<Result<Made<T>, S>>,
    ) {
        match &self.shared {
            Shared::Failed(failed) => ended.push(Ok(Made {
                frames,
                part: Err(failed.clone()),
            })),
            Shared::GivenUp => {}
            _ => {
                self.ready.insert(frames, (lane, renewing, recovered));
            }
        }
    }

    /// Nothing more of `lane` is begun.
    fn give_up(&mut self, lane: usize) {
        self.given_up[lane] = true;
        self.ready.retain(|_, (of, _, _)| *of != lane);
        self.recovering.remove(&lane);
        self.renews.retain(|of| *of != lane);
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

    /// What is given once these have ended.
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

    /// How many of a kind of step run at once, and the most there were.
    #[derive(Default)]
    struct Gauge {
        now: AtomicUsize,
        most: AtomicUsize,
    }

    impl Gauge {
        fn enter(&self) {
            let now = self.now.fetch_add(1, Ordering::Relaxed) + 1;
            self.most.fetch_max(now, Ordering::Relaxed);
        }
        fn leave(&self) {
            self.now.fetch_sub(1, Ordering::Relaxed);
        }
        fn most(&self) -> usize {
            self.most.load(Ordering::Relaxed)
        }
    }

    /// A platform that gives a pack and a part named by their frames, says
    /// what it was asked, and can be told to end otherwise.
    struct Told {
        asked: Mutex<Vec<String>>,
        shares: Says,
        bakes: Says,
        renders: Says,
        /// Polls a bake takes, and a render.
        slow_bake: fn(Stretch) -> u32,
        slow_render: fn(Stretch) -> u32,
        baking: Gauge,
        rendering: Gauge,
    }

    impl Told {
        fn new() -> Self {
            Self {
                asked: Mutex::new(Vec::new()),
                shares: |_| Ok(()),
                bakes: |_| Ok(()),
                renders: |_| Ok(()),
                slow_bake: |_| 0,
                slow_render: |_| 0,
                baking: Gauge::default(),
                rendering: Gauge::default(),
            }
        }

        fn asked(&self) -> Vec<String> {
            self.asked.lock().expect("lock").clone()
        }

        /// What was asked that begins so.
        fn asked_of(&self, start: &str) -> Vec<String> {
            self.asked()
                .into_iter()
                .filter(|a| a.starts_with(start))
                .collect()
        }

        /// Where in what was asked the first line beginning so is.
        fn at(&self, start: &str) -> usize {
            self.asked()
                .iter()
                .position(|a| a.starts_with(start))
                .unwrap_or_else(|| panic!("{start} was not asked: {:?}", self.asked()))
        }

        fn say(&self, line: String) {
            self.asked.lock().expect("lock").push(line);
        }
    }

    #[async_trait]
    impl Steps for Told {
        type Pack = Stretch;
        type Part = String;
        type Stop = &'static str;

        async fn shared(&self, asked: Try) -> Result<(), Ended<&'static str>> {
            self.say(format!("shared {} #{}", asked.frames, asked.number));
            (self.shares)(asked)
        }

        async fn bake(&self, asked: Try) -> Result<Stretch, Ended<&'static str>> {
            self.baking.enter();
            turns((self.slow_bake)(asked.frames)).await;
            self.baking.leave();
            self.say(format!("bake {} #{}", asked.frames, asked.number));
            (self.bakes)(asked).map(|()| asked.frames)
        }

        async fn render(&self, asked: Try, pack: &Stretch) -> Result<String, Ended<&'static str>> {
            self.rendering.enter();
            turns((self.slow_render)(asked.frames)).await;
            self.rendering.leave();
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
        futures_executor::block_on(make(film(frames), many, told).collect())
    }

    const ONE: Many = Many {
        bakes: 1,
        renders: 1,
        tries: 3,
        recoveries: 3,
    };

    /// The first frame of each part given, or why its chunk was given up.
    fn firsts(made: &[Result<Made<String>, &'static str>]) -> Vec<Result<u32, &'static str>> {
        made.iter()
            .map(|one| one.as_ref().map(|m| m.frames.first).map_err(|stop| *stop))
            .collect()
    }

    #[test]
    fn every_part_is_rendered_once_from_its_own_pack_after_the_shared_inputs() {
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
        // Each step once, the film's shared inputs once, for all its frames.
        let mut asked = told.asked();
        asked.sort();
        assert_eq!(
            asked,
            [
                "bake 1-30 #1",
                "bake 31-50 #1",
                "render 1-10 of 1-30 #1",
                "render 11-20 of 1-30 #1",
                "render 21-30 of 1-30 #1",
                "render 31-40 of 31-50 #1",
                "render 41-50 of 31-50 #1",
                "shared 1-50 #1",
            ]
        );
        assert!(told.at("shared") < told.at("render"));
        // A render follows its own pack's bake.
        assert!(told.at("bake 31-50") < told.at("render 31-40"));
    }

    #[test]
    fn bakes_and_renders_each_run_together_up_to_their_own_bound() {
        let told = Told {
            slow_bake: |_| 20,
            slow_render: |_| 20,
            ..Told::new()
        };
        let many = Many {
            bakes: 2,
            renders: 3,
            ..ONE
        };
        let given = made(&told, 300, many);
        assert_eq!(told.baking.most(), 2);
        assert_eq!(told.rendering.most(), 3);
        let order: Vec<Result<u32, &str>> = (0..30).map(|part| Ok(1 + 10 * part)).collect();
        assert_eq!(firsts(&given), order);

        // None at once is one.
        let told = Told {
            slow_bake: |_| 5,
            slow_render: |_| 5,
            ..Told::new()
        };
        let none = Many {
            bakes: 0,
            renders: 0,
            tries: 0,
            recoveries: 0,
        };
        assert_eq!(made(&told, 60, none).len(), 6);
        assert_eq!((told.baking.most(), told.rendering.most()), (1, 1));
    }

    #[test]
    fn a_chunk_renders_as_soon_as_its_own_pack_is_baked_whatever_the_one_before() {
        // The first pack is far the slowest: the second chunk is rendered
        // while it bakes, and given only after it, in the film's order.
        let told = Told {
            slow_bake: |frames| if frames.first == 1 { 400 } else { 0 },
            ..Told::new()
        };
        let many = Many { bakes: 2, ..ONE };
        let given = made(&told, 60, many);
        assert!(
            told.at("render 31-40") < told.at("bake 1-30"),
            "{:?}",
            told.asked()
        );
        assert_eq!(
            firsts(&given),
            [Ok(1), Ok(11), Ok(21), Ok(31), Ok(41), Ok(51)]
        );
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
        let tries = |part: &str| told.asked_of(&format!("render {part}")).len();
        assert_eq!((tries("1-10"), tries("11-20"), tries("21-30")), (3, 3, 1));
    }

    #[test]
    fn a_part_whose_pack_has_aged_goes_back_to_its_bake_as_many_times_as_it_may() {
        // The second part meets an old pack once, the third every time.
        let told = Told {
            renders: |asked| match (asked.frames.first, asked.renewing) {
                (11, false) | (21, _) => Err(Failed::until_baked("renewed").into()),
                _ => Ok(()),
            },
            ..Told::new()
        };
        let many = Many {
            recoveries: 2,
            ..ONE
        };
        let parts: Vec<_> = made(&told, 30, many)
            .into_iter()
            .map(|one| one.expect("no stop").part.is_ok())
            .collect();
        assert_eq!(parts, [true, true, false]);
        // The third part: its first render and its two recoveries.
        assert_eq!(told.asked_of("render 21-30").len(), 3);
        assert_eq!(told.asked_of("render 11-20").len(), 2);
        assert_eq!(told.asked_of("render 1-10").len(), 1);
        // Never more bakes than the first and one a recovery; the parts that
        // met the old pack together may share one.
        let bakes = told.asked_of("bake 1-30").len();
        assert!((2..=4).contains(&bakes), "{:?}", told.asked());

        // No recovery at all: a part that meets an old pack is missing.
        let told = Told {
            renders: |asked| match asked.frames.first {
                11 => Err(Failed::until_baked("renewed").into()),
                _ => Ok(()),
            },
            ..Told::new()
        };
        let none = Many {
            recoveries: 0,
            ..ONE
        };
        let parts: Vec<_> = made(&told, 30, none)
            .into_iter()
            .map(|one| one.expect("no stop").part.is_ok())
            .collect();
        assert_eq!(parts, [true, false, true]);
        assert_eq!(told.asked_of("bake").len(), 1);
    }

    #[test]
    fn parts_that_meet_an_old_pack_together_wait_on_one_bake_anew() {
        // Every part of the chunk meets the old pack, all rendering at once:
        // one bake answers them.
        let told = Told {
            renders: |asked| match asked.renewing {
                false => Err(Failed::until_baked("renewed").into()),
                true => Ok(()),
            },
            slow_render: |_| 10,
            ..Told::new()
        };
        let many = Many { renders: 3, ..ONE };
        let given = made(&told, 30, many);
        assert!(given
            .iter()
            .all(|one| one.as_ref().is_ok_and(|m| m.part.is_ok())));
        assert_eq!(told.asked_of("bake 1-30").len(), 2, "{:?}", told.asked());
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
        assert_eq!(
            told.asked_of("bake 1-30"),
            ["bake 1-30 #1", "bake 1-30 #2", "bake 1-30 #3"]
        );
        assert!(told
            .asked_of("render")
            .iter()
            .all(|a| !a.contains("of 1-30")));
    }

    #[test]
    fn shared_inputs_that_never_come_fail_every_part_and_render_nothing() {
        let told = Told {
            shares: |_| Err(Failed::once("the ground went away").into()),
            ..Told::new()
        };
        let given = made(&told, 60, ONE);
        assert_eq!(given.len(), 6);
        assert!(given.iter().all(|one| one
            .as_ref()
            .is_ok_and(|m| m.part == Err(Failed::once("the ground went away")))));
        assert_eq!(told.asked_of("shared").len(), 3);
        assert!(told.asked_of("render").is_empty());
    }

    #[test]
    fn a_chunk_given_up_is_said_once_and_no_part_after_its_hole_is_given() {
        let told = Told {
            renders: |asked| match asked.frames.first {
                11 => Err(Ended::Stopped("told to stop")),
                _ => Ok(()),
            },
            ..Told::new()
        };
        let given = made(&told, 60, ONE);
        assert_eq!(firsts(&given), [Ok(1), Err("told to stop")]);
        // Not tried again, nothing more of its chunk, and the next made.
        assert_eq!(told.asked_of("render 11-20").len(), 1);
        assert!(told.asked_of("render 21-30").is_empty());
        assert_eq!(told.asked_of("render").len(), 5, "{:?}", told.asked());
    }

    #[test]
    fn nothing_is_begun_that_is_not_read() {
        let told = Told::new();
        let lanes = film(300);
        let mut parts = std::pin::pin!(make(lanes, ONE, &told));
        let first = futures_executor::block_on(parts.next());
        assert_eq!(first.and_then(Result::ok).map(|m| m.frames.first), Some(1));
        assert!(told.asked_of("bake").len() < 10, "{:?}", told.asked());
    }

    #[test]
    fn a_failure_s_kind_reads_back_from_its_name() {
        for retry in [Retry::Same, Retry::Baked, Retry::Never] {
            assert_eq!(Retry::named(retry.name()), Some(retry));
        }
        assert_eq!(Retry::named("later"), None);
    }
}
