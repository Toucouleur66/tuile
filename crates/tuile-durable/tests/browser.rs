// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright lapoule.dev

//! A film made by the durable engine in a browser, its history in the
//! page's IndexedDB: made to its end, and resumed from the database after
//! the history that began it stopped answering.

#![cfg(target_arch = "wasm32")]

use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Once};
use std::time::Duration;

use async_trait::async_trait;
use tuile_durable::{indexed_db, produce_in, Film, Many, Session, Unjoined};
use tuile_film::make::{Ended, Steps, Try};
use tuile_film::parts::{lanes, Lane, Stretch};
use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_browser);

/// Panics in the page since the test began, the engine's own tasks' too: a
/// panic in a spawned task fails no test by itself, and leaves the page's
/// executor broken behind it.
static PANICS: AtomicU32 = AtomicU32::new(0);

fn counting_panics() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            PANICS.fetch_add(1, Ordering::SeqCst);
            before(info);
        }));
    });
}

async fn sleep(ms: u32) {
    gloo_timers::future::TimeoutFuture::new(ms).await;
}

/// Steps that say what they did; a render of `hangs` never ends.
#[derive(Default)]
struct Fake {
    said: RefCell<Vec<String>>,
    hangs: Option<u32>,
}

impl Fake {
    fn said(&self) -> Vec<String> {
        self.said.borrow().clone()
    }
    fn rendered(&self) -> usize {
        self.said()
            .iter()
            .filter(|s| s.starts_with("render "))
            .count()
    }
}

#[async_trait(?Send)]
impl Steps for Fake {
    type Pack = Stretch;
    type Part = ();
    type Stop = String;

    async fn shared(&self, _: Try) -> Result<(), Ended<String>> {
        self.said.borrow_mut().push("shared".into());
        Ok(())
    }

    async fn bake(&self, asked: Try) -> Result<Stretch, Ended<String>> {
        sleep(20).await;
        self.said
            .borrow_mut()
            .push(format!("bake {}", asked.frames));
        Ok(asked.frames)
    }

    async fn render(&self, asked: Try, pack: &Stretch) -> Result<(), Ended<String>> {
        if self.hangs == Some(asked.frames.first) {
            std::future::pending::<()>().await;
        }
        sleep(10).await;
        self.said.borrow_mut().push(format!(
            "render {pack}/{} try {}",
            asked.frames, asked.number
        ));
        Ok(())
    }
}

#[async_trait(?Send)]
impl Film for Fake {
    type Made = usize;

    async fn join(&self) -> Result<usize, Unjoined> {
        self.said.borrow_mut().push("join".into());
        Ok(self.rendered())
    }
}

fn film(last: u32) -> (Stretch, Vec<Lane>) {
    let frames = Stretch { first: 1, last };
    (frames, lanes(frames, 30, 10).expect("lanes"))
}

fn many() -> Many {
    Many {
        bakes: 1,
        renders: 3,
        tries: 1,
        recoveries: 0,
    }
}

fn session(instance: &str) -> Session<'_> {
    Session {
        instance,
        poll: Duration::from_millis(10),
        claim: Duration::from_secs(2),
    }
}

/// A unique database per run: a page's IndexedDB outlives the test.
fn database(what: &str) -> String {
    format!("tuile-durable-{what}-{}", js_sys::Date::now())
}

#[wasm_bindgen_test]
async fn a_film_is_made_with_its_history_in_indexed_db() {
    counting_panics();
    let history = Arc::new(indexed_db::open(&database("made")).await.expect("database"));
    let (frames, lanes) = film(60);
    let fake = Arc::new(Fake::default());
    let made = produce_in(
        history,
        fake.clone(),
        lanes,
        frames,
        many(),
        &session("film-1"),
    )
    .await
    .expect("film");
    assert_eq!(made, 6, "{:?}", fake.said());
    assert_eq!(fake.said().first().map(String::as_str), Some("shared"));
    assert_eq!(fake.said().last().map(String::as_str), Some("join"));
    assert_eq!(PANICS.load(Ordering::SeqCst), 0, "a panic in the page");
}

/// The history that began the film stops answering once two of its three
/// parts are rendered, the third hanging; the database opened again resumes
/// it: nothing baked or shared again, only the part under way, then the join.
#[wasm_bindgen_test]
async fn a_film_resumes_from_indexed_db_doing_only_what_is_left() {
    counting_panics();
    let name = database("resumed");
    let (frames, lanes) = film(30);

    let first = Arc::new(Fake {
        hangs: Some(21),
        ..Fake::default()
    });
    let history = Arc::new(indexed_db::open(&name).await.expect("database"));
    {
        let (history, first, lanes) = (history.clone(), first.clone(), lanes.clone());
        wasm_bindgen_futures::spawn_local(async move {
            let _ = produce_in(history, first, lanes, frames, many(), &session("film-2")).await;
        });
    }
    while first.rendered() < 2 {
        sleep(10).await;
    }
    // What ended is written to the history before it is said.
    sleep(300).await;
    history.close();

    let fake = Arc::new(Fake::default());
    let reopened = Arc::new(indexed_db::open(&name).await.expect("database"));
    let made = produce_in(
        reopened,
        fake.clone(),
        lanes,
        frames,
        many(),
        &session("film-2"),
    )
    .await
    .expect("film");
    assert_eq!(made, 1, "{:?}", fake.said());
    assert_eq!(fake.said(), ["render 1-30/21-30 try 1", "join"]);
    assert_eq!(PANICS.load(Ordering::SeqCst), 0, "a panic in the page");
}
