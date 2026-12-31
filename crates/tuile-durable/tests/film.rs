// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright lapoule.dev

//! A film made by the durable engine from fake steps: bounds, order,
//! retries, recoveries, and a production resumed after its process died.

#![cfg(not(target_arch = "wasm32"))]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tuile_durable::{
    produce, produce_in, Engine, Error, Film, GivenUp, Many, MemoryHistory, Session, Unjoined,
};
use tuile_film::make::{Ended, Failed, Steps, Try};
use tuile_film::parts::{lanes, Lane, Stretch};

/// How many run at once, and the most there ever were.
#[derive(Default)]
struct Gauge {
    now: AtomicUsize,
    most: AtomicUsize,
}

impl Gauge {
    fn enter(&self) {
        let now = self.now.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(now, Ordering::SeqCst);
    }
    fn leave(&self) {
        self.now.fetch_sub(1, Ordering::SeqCst);
    }
    fn most(&self) -> usize {
        self.most.load(Ordering::SeqCst)
    }
}

/// Steps that say what they did, take a while, and fail as told.
struct Fake {
    said: Mutex<Vec<String>>,
    bakes: Gauge,
    renders: Gauge,
    /// How a render ends, by its part's first frame and its try.
    render: fn(Try) -> Result<(), Failed>,
    /// How the pack's bake ends, by its try.
    bake: fn(Try) -> Result<(), Failed>,
    /// A part whose render never ends: its process dies under it.
    hangs: Option<u32>,
    /// Parts the join does not find, at each of its first tries.
    gone: Vec<Stretch>,
    lost: u32,
    joins: AtomicUsize,
}

impl Fake {
    fn new() -> Self {
        Self {
            said: Mutex::new(Vec::new()),
            bakes: Gauge::default(),
            renders: Gauge::default(),
            render: |_| Ok(()),
            bake: |_| Ok(()),
            hangs: None,
            gone: Vec::new(),
            lost: 0,
            joins: AtomicUsize::new(0),
        }
    }
    fn say(&self, what: String) {
        self.said.lock().expect("what was said").push(what);
    }
    fn said(&self) -> Vec<String> {
        self.said.lock().expect("what was said").clone()
    }
}

#[async_trait]
impl Steps for Fake {
    type Pack = Stretch;
    type Part = ();
    type Stop = String;

    async fn shared(&self, _: Try) -> Result<(), Ended<String>> {
        self.say("shared".into());
        Ok(())
    }

    async fn bake(&self, asked: Try) -> Result<Stretch, Ended<String>> {
        self.bakes.enter();
        tokio::time::sleep(Duration::from_millis(30)).await;
        self.bakes.leave();
        let again = if asked.renewing { "bake-again" } else { "bake" };
        self.say(format!("{again} {}", asked.frames));
        (self.bake)(asked)?;
        Ok(asked.frames)
    }

    async fn render(&self, asked: Try, pack: &Stretch) -> Result<(), Ended<String>> {
        if self.hangs == Some(asked.frames.first) {
            std::future::pending::<()>().await;
        }
        self.renders.enter();
        tokio::time::sleep(Duration::from_millis(20)).await;
        self.renders.leave();
        let ended = (self.render)(asked);
        let how = if ended.is_ok() { "render" } else { "refused" };
        self.say(format!(
            "{how} {pack}/{} try {}",
            asked.frames, asked.number
        ));
        ended.map_err(Ended::Failed)
    }
}

#[async_trait]
impl Film for Fake {
    type Made = usize;

    async fn join(&self) -> Result<usize, Unjoined> {
        self.say("join".into());
        let nth = self.joins.fetch_add(1, Ordering::SeqCst) as u32;
        if nth < self.lost && !self.gone.is_empty() {
            return Err(Unjoined::Missing(self.gone.clone()));
        }
        Ok(self
            .said()
            .iter()
            .filter(|s| s.starts_with("render "))
            .count())
    }
}

fn film(frames: (u32, u32), pack: u32, part: u32) -> (Stretch, Vec<Lane>) {
    let frames = Stretch {
        first: frames.0,
        last: frames.1,
    };
    (frames, lanes(frames, pack, part).expect("lanes"))
}

fn many(bakes: usize, renders: usize, tries: u32, recoveries: u32) -> Many {
    Many {
        bakes,
        renders,
        tries,
        recoveries,
    }
}

fn engine<'a>(history: &'a std::path::Path, instance: &'a str) -> Engine<'a> {
    Engine {
        history,
        instance,
        poll: Duration::from_millis(10),
        claim: Duration::from_secs(2),
    }
}

/// What every chunk needs comes first and once; each render after its own
/// chunk's bake; never more bakes or renders at once than said; then the
/// join, once.
#[tokio::test(flavor = "multi_thread")]
async fn every_part_is_made_within_its_bounds_each_after_its_own_bake() {
    let dir = tempfile::tempdir().unwrap();
    let history = dir.path().join("history.db");
    let (frames, lanes) = film((1, 120), 30, 10);
    let fake = Arc::new(Fake::new());
    let made = produce(
        fake.clone(),
        lanes,
        frames,
        many(2, 3, 1, 0),
        &engine(&history, "film-1"),
    )
    .await
    .expect("film");
    assert_eq!(made, 12);
    let said = fake.said();
    assert_eq!(said.first().map(String::as_str), Some("shared"));
    assert_eq!(said.iter().filter(|s| *s == "shared").count(), 1);
    assert_eq!(said.last().map(String::as_str), Some("join"));
    for (i, line) in said.iter().enumerate() {
        if let Some(rest) = line.strip_prefix("render ") {
            let pack = rest.split('/').next().unwrap();
            let baked = said
                .iter()
                .position(|s| *s == format!("bake {pack}"))
                .expect("its bake");
            assert!(baked < i, "{line} before its bake: {said:?}");
        }
    }
    assert!(
        fake.bakes.most() <= 2,
        "{} bakes at once",
        fake.bakes.most()
    );
    assert!(
        fake.renders.most() <= 3,
        "{} renders at once",
        fake.renders.most()
    );
    assert!(fake.renders.most() > 1, "renders ran one at a time");
}

/// A render that fails once is tried again; one that finds its pack out of
/// date has it baked anew and renders from it; past its recoveries, it is
/// given up and named.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_render_is_tried_again_and_a_stale_pack_baked_anew() {
    let dir = tempfile::tempdir().unwrap();
    let (frames, lanes) = film((1, 30), 30, 10);
    let mut fake = Fake::new();
    fake.render = |asked| match (asked.frames.first, asked.number, asked.renewing) {
        (1, 1, _) => Err(Failed::once("the card went away")),
        (11, _, false) => Err(Failed::until_baked("tiles changed")),
        _ => Ok(()),
    };
    let fake = Arc::new(fake);
    let made = produce(
        fake.clone(),
        lanes.clone(),
        frames,
        many(1, 2, 2, 1),
        &engine(&dir.path().join("a.db"), "film-2"),
    )
    .await
    .expect("film");
    assert_eq!(made, 3);
    let said = fake.said();
    assert!(
        said.contains(&"render 1-30/1-10 try 2".to_string()),
        "{said:?}"
    );
    let again = said
        .iter()
        .position(|s| s == "bake-again 1-30")
        .expect("baked anew");
    let rendered = said
        .iter()
        .position(|s| s.starts_with("render 1-30/11-20"))
        .expect("rendered");
    assert!(again < rendered, "{said:?}");

    // No recovery allowed: the part is given up.
    let mut fake = Fake::new();
    fake.render = |asked| match asked.frames.first {
        11 => Err(Failed::until_baked("tiles changed")),
        _ => Ok(()),
    };
    let ended = produce(
        Arc::new(fake),
        lanes,
        frames,
        many(1, 2, 2, 0),
        &engine(&dir.path().join("b.db"), "film-3"),
    )
    .await;
    assert_eq!(
        ended,
        Err(Error::Missing(vec![GivenUp {
            frames: Stretch {
                first: 11,
                last: 20
            },
            why: "tiles changed".into()
        }]))
    );
}

/// A production whose process dies mid-film, asked again under its name,
/// does not do again what ended: no bake, nothing shared, only the render
/// that was under way, then the join.
#[test]
fn a_production_resumed_after_its_process_died_does_only_what_is_left() {
    let dir = tempfile::tempdir().unwrap();
    let history = dir.path().join("history.db");
    let (frames, lanes) = film((1, 30), 30, 10);

    // The first process: its render of 21-30 never ends; the process is
    // dropped, every task with it, once the other two are rendered.
    let first = Arc::new(Fake {
        hangs: Some(21),
        ..Fake::new()
    });
    {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (fake, lanes, history) = (first.clone(), lanes.clone(), history.clone());
        rt.spawn(async move {
            let _ = produce(
                fake,
                lanes,
                frames,
                many(1, 3, 1, 0),
                &engine(&history, "film-4"),
            )
            .await;
        });
        rt.block_on(async {
            while first
                .said()
                .iter()
                .filter(|s| s.starts_with("render "))
                .count()
                < 2
            {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            // What ended is written to the history before it is said.
            tokio::time::sleep(Duration::from_millis(300)).await;
        });
        rt.shutdown_background();
    }

    let second = Arc::new(Fake::new());
    let rt = tokio::runtime::Runtime::new().unwrap();
    let made = rt
        .block_on(produce(
            second.clone(),
            lanes,
            frames,
            many(1, 3, 1, 0),
            &engine(&history, "film-4"),
        ))
        .expect("film");
    assert_eq!(made, 1, "{:?}", second.said());
    assert_eq!(second.said(), ["render 1-30/21-30 try 1", "join"]);
}

/// Parts the join finds gone — a cache purged under the film — are made
/// again, their pack baked, then the film joined again; never more often
/// than the recoveries.
#[tokio::test(flavor = "multi_thread")]
async fn parts_the_join_finds_gone_are_made_again_then_joined() {
    let dir = tempfile::tempdir().unwrap();
    let (frames, lanes) = film((1, 60), 30, 10);
    let gone = vec![Stretch {
        first: 11,
        last: 20,
    }];
    let fake = Arc::new(Fake {
        gone: gone.clone(),
        lost: 1,
        ..Fake::new()
    });
    produce(
        fake.clone(),
        lanes.clone(),
        frames,
        many(1, 2, 1, 1),
        &engine(&dir.path().join("a.db"), "film-5"),
    )
    .await
    .expect("film");
    let said = fake.said();
    let count = |what: &str| said.iter().filter(|s| s.as_str() == what).count();
    assert_eq!(count("render 1-30/11-20 try 1"), 2, "{said:?}");
    assert_eq!(count("render 1-30/1-10 try 1"), 1, "{said:?}");
    assert_eq!(count("bake 1-30"), 2, "{said:?}");
    assert_eq!(count("bake 31-60"), 1, "{said:?}");
    assert_eq!(count("join"), 2, "{said:?}");
    assert_eq!(said.last().map(String::as_str), Some("join"));

    // Gone at every join: past the recoveries, the parts are named.
    let fake = Arc::new(Fake {
        gone: gone.clone(),
        lost: u32::MAX,
        ..Fake::new()
    });
    let ended = produce(
        fake.clone(),
        lanes,
        frames,
        many(1, 2, 1, 1),
        &engine(&dir.path().join("b.db"), "film-6"),
    )
    .await;
    let named: Vec<GivenUp> = gone
        .into_iter()
        .map(|frames| GivenUp {
            frames,
            why: "the join did not find it".into(),
        })
        .collect();
    assert_eq!(ended, Err(Error::Missing(named)));
    assert_eq!(fake.said().iter().filter(|s| *s == "join").count(), 2);
}

/// The same film on a history held in memory, given as a provider: the
/// workflow does not depend on where its history is kept.
#[tokio::test(flavor = "multi_thread")]
async fn a_film_is_made_on_a_history_held_in_memory() {
    let (frames, lanes) = film((1, 60), 30, 10);
    let fake = Arc::new(Fake::new());
    let session = Session {
        instance: "film-7",
        poll: Duration::from_millis(10),
        claim: Duration::from_secs(2),
    };
    let made = produce_in(
        Arc::new(MemoryHistory::new()),
        fake.clone(),
        lanes,
        frames,
        many(2, 2, 1, 0),
        &session,
    )
    .await
    .expect("film");
    assert_eq!(made, 6);
    let said = fake.said();
    assert_eq!(said.first().map(String::as_str), Some("shared"));
    assert_eq!(said.last().map(String::as_str), Some("join"));
}

/// A part given up says why. The reason is the step's own: a render that
/// will not come good, or the pack every part of a chunk waits on. Without
/// it the film ends naming frames and nothing else, and what went wrong is
/// read nowhere — a worker that dies on every part reads exactly like a
/// worker that was never asked.
#[tokio::test(flavor = "multi_thread")]
async fn a_part_given_up_names_why() {
    let dir = tempfile::tempdir().unwrap();
    let (frames, lanes) = film((1, 20), 30, 10);

    // A render that another try would only repeat.
    let mut fake = Fake::new();
    fake.render = |asked| match asked.frames.first {
        11 => Err(Failed::for_good("the worker died: no device")),
        _ => Ok(()),
    };
    let said = produce(
        Arc::new(fake),
        lanes.clone(),
        frames,
        many(1, 2, 2, 0),
        &engine(&dir.path().join("why-render.db"), "film-why-render"),
    )
    .await
    .expect_err("given up")
    .to_string();
    assert!(said.contains("frames 11-20"), "{said}");
    assert!(said.contains("the worker died: no device"), "{said}");

    // The pack a chunk needs: every part of it is given up, each saying what
    // the bake said, not merely that it is gone.
    let mut fake = Fake::new();
    fake.bake = |_| Err(Failed::for_good("the bake worker never answered"));
    let said = produce(
        Arc::new(fake),
        lanes,
        frames,
        many(1, 2, 2, 0),
        &engine(&dir.path().join("why-bake.db"), "film-why-bake"),
    )
    .await
    .expect_err("given up")
    .to_string();
    assert!(said.contains("frames 1-10"), "{said}");
    assert!(said.contains("frames 11-20"), "{said}");
    assert!(said.contains("the bake worker never answered"), "{said}");
}
