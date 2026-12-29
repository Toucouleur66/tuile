// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A page's film made on workers: its packs baked and its parts rendered
//! each on a worker of its own, as many at once as the machine holds
//! ([`crate::crew`]).
//!
//! ```text
//!   page: film::start ──▶ make (tuile_film::make) ──▶ Pool ──postMessage──▶ worker: serve
//!                                                          ◀── Frame, Done ──┘
//!   every artifact in the private file system, which the page and its workers share
//! ```
//!
//! A worker runs the host's own wasm, the same module as its page: the host
//! gives the film a function that makes one ([`Workers::make`]), whose
//! script calls [`serve`]. What a worker cannot be sent — the host's
//! sources, its extensions, its module stores — it is equipped with there,
//! by the host, from the word the page passes along ([`Workers::context`]).
//!
//! A worker does one step at a time. Its film is built once, from the brief
//! the page sends it first: the scene document, the ground under the camera
//! the page read, the layers. Its packs and parts go to the private file
//! system, under the keys a farm writes them under; the page reads only
//! their names back.
//!
//! **A worker is never a hole.** A worker that dies — a panic, a script
//! that would not load — is dropped and its step tried again on another; a
//! render worker whose GPU gives out is dropped and never started again
//! ([`Crew::lost`]), its step tried again on those left.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use futures_channel::{mpsc, oneshot};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tuile_bake::hosted::{bake_over, Over};
use tuile_film::artifacts::{Artifacts, Keys};
use tuile_film::make::{Ended, Failed, Steps, Try};
use tuile_film::parts::Stretch;
use tuile_film::{BakedView, Hosted, SceneFilm};
use tuile_film_render::observe::FrameOut;
use tuile_film_render::source::Cache;
use tuile_film_render::{Film, Observer, Order, Sources, Tone};
use tuile_repository::Objects;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

use crate::chunks::OpfsChunks;
use crate::crew::{Crew, Lost};
use crate::film::{bake_host, baked, look_of, views_suns, Ground};
use crate::kept::{KeptTiles, OpfsKept};
use crate::opfs::Opfs;
use crate::part::{render_part_previewed, webgpu, Encoding, Preview};
use crate::webcodecs::Video;

/// How a page's film gets its workers.
pub struct Workers {
    /// Makes a worker running the host's wasm, whose script calls
    /// [`serve`]: `() => new Worker(new URL("./film-worker.js",
    /// import.meta.url), { type: "module" })`.
    pub make: js_sys::Function,
    /// What each worker's [`serve`] is handed to equip itself with: the
    /// host's own word (where its sources are, which extensions it offers).
    pub context: serde_json::Value,
    /// The machine, when the host states it; `None`: as the browser says
    /// ([`crate::crew::Machine::said`]).
    pub machine: Option<crate::crew::Machine>,
    /// How many render and bake workers, when the host states it: honoured
    /// as it is, or the film refused when the GPU's budget or the bakes'
    /// memory cannot hold them (`Crew::stated`). `None`: as many as the
    /// cores and the memory allow.
    pub count: Option<crate::crew::Count>,
}

/// What a worker is equipped with by its host: what a page could not send.
pub struct Equipment {
    pub hosted: Hosted,
    pub ground: Ground,
    /// Where the host keeps authors' camera modules ([`crate::film::Job`]).
    pub modules: Vec<Arc<dyn tuile_module::ModuleStore>>,
}

/// What a worker is told of its film, once, before its first step.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Brief {
    /// The scene document, in its canonical JSON.
    pub document: String,
    pub fps: f64,
    pub size: [u32; 2],
    pub supersample: u32,
    pub video: Codec,
    pub bits_per_second: f64,
    pub key_every: u32,
    /// The production's directory in the private file system.
    pub name: String,
    /// The ground under the camera, as the page read it.
    pub heights: Option<Vec<Option<f64>>>,
    pub terrain_layer: String,
    pub imagery_layer: String,
    /// Whether the imagery is cut in two at its root (geographic).
    pub geographic: bool,
    /// The look the host asks for ([`crate::film::Job`]).
    pub atmosphere: bool,
    pub shadow: Option<f32>,
    pub night_ev: Option<f32>,
    /// What each render worker shows of what it draws; `None`: nothing.
    pub preview: Option<Preview>,
    pub context: serde_json::Value,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) enum Codec {
    Av1,
    H264,
}

impl From<Video> for Codec {
    fn from(video: Video) -> Self {
        match video {
            Video::Av1 => Codec::Av1,
            Video::H264 => Codec::H264,
        }
    }
}

impl From<Codec> for Video {
    fn from(codec: Codec) -> Self {
        match codec {
            Codec::Av1 => Video::Av1,
            Codec::H264 => Video::H264,
        }
    }
}

/// What the page tells a worker.
#[derive(Debug, Clone, Serialize, Deserialize)]
enum ToWorker {
    Brief(Box<Brief>),
    /// Bake `pack`'s frames, holding at most `bound` bytes.
    Bake {
        pack: Stretch,
        bound: u64,
    },
    /// Render `part`'s frames from `pack`'s pack.
    Render {
        pack: Stretch,
        part: Stretch,
    },
}

/// What a worker tells its page.
#[derive(Debug, Clone, Serialize, Deserialize)]
enum FromWorker {
    /// Its module loaded, it listens.
    Ready,
    /// A frame of its part drawn and encoded.
    Frame,
    /// A picture of the film's frame it drew: transferred beside the
    /// message, never written in it.
    Preview(u32, #[serde(skip)] Option<web_sys::ImageBitmap>),
    /// Its step ended.
    Done(Answer),
    /// It died: its wasm is gone.
    Panicked(String),
}

/// How a step ended.
#[derive(Debug, Clone, Serialize, Deserialize)]
enum Answer {
    /// A pack of so many bytes kept under its key.
    Baked { bytes: usize },
    /// A part of so many bytes kept under its key.
    Rendered { bytes: usize },
    /// The step failed; `lost` when the worker's GPU gave out.
    Failed { why: String, lost: Option<Lost> },
}

/// A worker's role: render workers hold a GPU device, bake workers none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Bake = 0,
    Render = 1,
}

// ---------------------------------------------------------------- the page

/// One worker, as the page holds it.
struct Hand {
    worker: web_sys::Worker,
    /// Its place among the workers of its role, from 0: a worker gone
    /// leaves it to the next one made.
    slot: usize,
    inbox: mpsc::UnboundedReceiver<FromWorker>,
    _on_message: Closure<dyn FnMut(web_sys::MessageEvent)>,
    _on_error: Closure<dyn FnMut(web_sys::Event)>,
}

/// What became of a worker after its step.
enum Fate {
    Kept,
    Gone,
}

/// The page's workers: as many of each role at once as the crew keeps.
pub(crate) struct Pool {
    make: js_sys::Function,
    brief: String,
    crew: RefCell<Crew>,
    idle: RefCell<[Vec<Hand>; 2]>,
    live: [Cell<usize>; 2],
    waiting: RefCell<Vec<oneshot::Sender<()>>>,
    /// Every worker's outbox, to be closed when the film stops.
    outboxes: RefCell<Vec<Rc<RefCell<Option<mpsc::UnboundedSender<FromWorker>>>>>>,
    workers: RefCell<Vec<web_sys::Worker>>,
    stopped: Cell<bool>,
    frame: Rc<dyn Fn()>,
    /// Which places of each role are taken.
    slots: RefCell<[Vec<bool>; 2]>,
    /// Told each render worker's preview: its place, the frame, the picture.
    preview: Option<Previewed>,
}

/// Where a pool's previews go: the render worker's place, the film's
/// frame, the picture.
pub(crate) type Previewed = Rc<dyn Fn(usize, u32, web_sys::ImageBitmap)>;

impl Pool {
    pub(crate) fn new(
        make: js_sys::Function,
        brief: &Brief,
        crew: Crew,
        frame: Rc<dyn Fn()>,
        preview: Option<Previewed>,
    ) -> Result<Self, String> {
        let brief = serde_json::to_string(&ToWorker::Brief(Box::new(brief.clone())))
            .map_err(|e| e.to_string())?;
        Ok(Self {
            make,
            brief,
            crew: RefCell::new(crew),
            idle: RefCell::new([Vec::new(), Vec::new()]),
            live: [Cell::new(0), Cell::new(0)],
            waiting: RefCell::new(Vec::new()),
            outboxes: RefCell::new(Vec::new()),
            workers: RefCell::new(Vec::new()),
            stopped: Cell::new(false),
            frame,
            slots: RefCell::new([Vec::new(), Vec::new()]),
            preview,
        })
    }

    /// Every worker ended, every step under way failed, none begun.
    pub(crate) fn stop(&self) {
        self.stopped.set(true);
        for worker in self.workers.borrow_mut().drain(..) {
            worker.terminate();
        }
        for outbox in self.outboxes.borrow_mut().drain(..) {
            outbox.borrow_mut().take();
        }
        self.wake();
    }

    pub(crate) fn stopped(&self) -> bool {
        self.stopped.get()
    }

    fn cap(&self, role: Role) -> usize {
        let crew = self.crew.borrow();
        match role {
            Role::Bake => crew.bakes(),
            Role::Render => crew.renders(),
        }
    }

    fn wake(&self) {
        for waiter in self.waiting.borrow_mut().drain(..) {
            let _ = waiter.send(());
        }
    }

    /// A worker of `role`: an idle one, a new one while the crew holds
    /// more, or the next one given back.
    async fn hand(&self, role: Role) -> Result<Hand, String> {
        loop {
            if self.stopped.get() {
                return Err("stopped".into());
            }
            if let Some(hand) = self.idle.borrow_mut()[role as usize].pop() {
                return Ok(hand);
            }
            let live = &self.live[role as usize];
            if live.get() < self.cap(role) {
                live.set(live.get() + 1);
                let spawned = self.spawn(role).await;
                if spawned.is_err() {
                    live.set(live.get() - 1);
                    self.wake();
                }
                return spawned;
            }
            let (sender, receiver) = oneshot::channel();
            self.waiting.borrow_mut().push(sender);
            let _ = receiver.await;
        }
    }

    fn give_back(&self, role: Role, hand: Hand, fate: Fate) {
        let live = &self.live[role as usize];
        match fate {
            Fate::Kept if live.get() <= self.cap(role) && !self.stopped.get() => {
                self.idle.borrow_mut()[role as usize].push(hand);
            }
            _ => {
                hand.worker.terminate();
                self.free(role, hand.slot);
                live.set(live.get().saturating_sub(1));
            }
        }
        self.wake();
    }

    /// The first place of `role` no worker holds, now taken.
    fn take_slot(&self, role: Role) -> usize {
        let mut slots = self.slots.borrow_mut();
        let slots = &mut slots[role as usize];
        let slot = slots.iter().position(|taken| !taken).unwrap_or(slots.len());
        if slot == slots.len() {
            slots.push(true);
        } else {
            slots[slot] = true;
        }
        slot
    }

    fn free(&self, role: Role, slot: usize) {
        if let Some(taken) = self.slots.borrow_mut()[role as usize].get_mut(slot) {
            *taken = false;
        }
    }

    /// A new worker of `role`, ready and briefed.
    async fn spawn(&self, role: Role) -> Result<Hand, String> {
        let worker: web_sys::Worker = self
            .make
            .call0(&JsValue::NULL)
            .map_err(|e| format!("the host's worker: {}", said(&e)))?
            .dyn_into()
            .map_err(|_| "the host's worker maker gave no Worker".to_string())?;
        let (sender, inbox) = mpsc::unbounded();
        let outbox = Rc::new(RefCell::new(Some(sender)));
        let on_message = {
            let outbox = outbox.clone();
            Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |e: web_sys::MessageEvent| {
                let heard = heard(&e.data())
                    .unwrap_or_else(|| FromWorker::Panicked("a message not understood".into()));
                if let Some(outbox) = outbox.borrow().as_ref() {
                    let _ = outbox.unbounded_send(heard);
                }
            })
        };
        let on_error = {
            let outbox = outbox.clone();
            Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
                e.prevent_default();
                let message = js_sys::Reflect::get(&e, &"message".into())
                    .ok()
                    .and_then(|m| m.as_string())
                    .unwrap_or_else(|| "its script did not run".into());
                if let Some(outbox) = outbox.borrow().as_ref() {
                    let _ = outbox.unbounded_send(FromWorker::Panicked(message));
                }
            })
        };
        worker.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        worker.set_onerror(Some(on_error.as_ref().unchecked_ref()));
        self.outboxes.borrow_mut().push(outbox);
        self.workers.borrow_mut().push(worker.clone());
        let mut hand = Hand {
            worker,
            slot: self.take_slot(role),
            inbox,
            _on_message: on_message,
            _on_error: on_error,
        };
        match hand.inbox.next().await {
            Some(FromWorker::Ready) => {}
            Some(FromWorker::Panicked(why)) => {
                hand.worker.terminate();
                self.free(role, hand.slot);
                return Err(format!("a worker died as it started: {why}"));
            }
            _ => {
                hand.worker.terminate();
                self.free(role, hand.slot);
                return Err("stopped".into());
            }
        }
        if let Err(e) = hand.worker.post_message(&JsValue::from_str(&self.brief)) {
            hand.worker.terminate();
            self.free(role, hand.slot);
            return Err(said(&e));
        }
        Ok(hand)
    }

    /// `asked` done by a worker of `role`.
    async fn run(&self, role: Role, asked: ToWorker) -> Result<Answer, String> {
        let mut hand = self.hand(role).await?;
        let text = serde_json::to_string(&asked).map_err(|e| e.to_string())?;
        if let Err(e) = hand.worker.post_message(&JsValue::from_str(&text)) {
            self.give_back(role, hand, Fate::Gone);
            return Err(said(&e));
        }
        let ended = loop {
            match hand.inbox.next().await {
                Some(FromWorker::Frame) => (self.frame)(),
                Some(FromWorker::Preview(frame, Some(picture))) => match &self.preview {
                    Some(preview) => preview(hand.slot, frame, picture),
                    None => picture.close(),
                },
                Some(FromWorker::Preview(_, None)) => {}
                Some(FromWorker::Done(answer)) => break Ok(answer),
                Some(FromWorker::Panicked(why)) => break Err(format!("a worker died: {why}")),
                Some(FromWorker::Ready) => {}
                None => break Err("stopped".into()),
            }
        };
        let fate = match &ended {
            Ok(Answer::Failed {
                lost: Some(lost), ..
            }) => {
                self.crew.borrow_mut().lost(*lost);
                Fate::Gone
            }
            Ok(_) => Fate::Kept,
            Err(_) => Fate::Gone,
        };
        self.give_back(role, hand, fate);
        ended
    }
}

/// What a worker's message says: a step's word, in JSON; or a preview, an
/// object `{ preview: frame, picture }`.
fn heard(data: &JsValue) -> Option<FromWorker> {
    if let Some(text) = data.as_string() {
        return serde_json::from_str(&text).ok();
    }
    let frame = js_sys::Reflect::get(data, &"preview".into())
        .ok()?
        .as_f64()?;
    let picture = js_sys::Reflect::get(data, &"picture".into())
        .ok()?
        .dyn_into::<web_sys::ImageBitmap>()
        .ok()?;
    Some(FromWorker::Preview(frame as u32, Some(picture)))
}

fn said(e: &JsValue) -> String {
    e.as_string()
        .or_else(|| {
            js_sys::Reflect::get(e, &"message".into())
                .ok()
                .and_then(|m| m.as_string())
        })
        .unwrap_or_else(|| format!("{e:?}"))
}

/// The film's steps, each done on a worker of the pool.
pub(crate) struct PageSteps {
    pub(crate) pool: Rc<Pool>,
    /// What each bake may hold.
    pub(crate) bound: u64,
    /// Told each pack baked, of so many bytes.
    pub(crate) baked: Rc<dyn Fn(usize)>,
    /// Where the parts are kept, and the film joined.
    pub(crate) files: Opfs,
    /// Every part, in the film's order.
    pub(crate) parts: Vec<Stretch>,
}

impl PageSteps {
    fn ended(&self, why: String) -> Ended<String> {
        if self.pool.stopped() {
            Ended::Stopped(why)
        } else {
            Ended::Failed(Failed::once(why))
        }
    }
}

#[async_trait::async_trait(?Send)]
impl Steps for PageSteps {
    type Pack = Stretch;
    type Part = Stretch;
    type Stop = String;

    /// A page's film needs nothing made once beyond what the page read
    /// before its first step.
    async fn shared(&self, _: Try) -> Result<(), Ended<String>> {
        Ok(())
    }

    async fn bake(&self, asked: Try) -> Result<Stretch, Ended<String>> {
        let pack = asked.frames;
        match self
            .pool
            .run(
                Role::Bake,
                ToWorker::Bake {
                    pack,
                    bound: self.bound,
                },
            )
            .await
        {
            Ok(Answer::Baked { bytes }) => {
                (self.baked)(bytes);
                Ok(pack)
            }
            Ok(Answer::Failed { why, .. }) => Err(self.ended(format!("the pack {pack}: {why}"))),
            Ok(other) => Err(self.ended(format!("the pack {pack}: {other:?}"))),
            Err(why) => Err(self.ended(format!("the pack {pack}: {why}"))),
        }
    }

    async fn render(&self, asked: Try, pack: &Stretch) -> Result<Stretch, Ended<String>> {
        let part = asked.frames;
        match self
            .pool
            .run(Role::Render, ToWorker::Render { pack: *pack, part })
            .await
        {
            Ok(Answer::Rendered { .. }) => Ok(part),
            Ok(Answer::Failed { why, .. }) => Err(self.ended(format!("the part {part}: {why}"))),
            Ok(other) => Err(self.ended(format!("the part {part}: {other:?}"))),
            Err(why) => Err(self.ended(format!("the part {part}: {why}"))),
        }
    }
}

/// The parts, kept, joined into the film, which is kept beside them: its
/// size. Parts gone since they were made are said, to be made again.
#[async_trait::async_trait(?Send)]
impl tuile_durable::Film for PageSteps {
    type Made = usize;

    async fn join(&self) -> Result<usize, tuile_durable::Unjoined> {
        let mut segments = Vec::with_capacity(self.parts.len());
        let mut missing = Vec::new();
        for part in &self.parts {
            match self.files.get(&keys().segment(*part)).await {
                Ok(Some(bytes)) => segments.push(bytes),
                Ok(None) => missing.push(*part),
                Err(e) => return Err(e.to_string().into()),
            }
        }
        if !missing.is_empty() {
            return Err(tuile_durable::Unjoined::Missing(missing));
        }
        let segments: Vec<&[u8]> = segments.iter().map(Vec::as_slice).collect();
        let (mp4, _) = tuile_mp4::film::join_bytes(&segments).map_err(|e| e.to_string())?;
        let bytes = mp4.len();
        self.files
            .put(&keys().film(), mp4)
            .await
            .map_err(|e| e.to_string())?;
        Ok(bytes)
    }
}

// -------------------------------------------------------------- the worker

/// Where a worker's film's artifacts are kept.
pub(crate) fn keys() -> Keys {
    Keys::new("packs", "film")
}

/// The private file system's directory of production `name`.
pub(crate) fn directory(name: &str) -> String {
    format!("tuile-film/{name}")
}

fn post(said: &FromWorker) {
    let scope: web_sys::DedicatedWorkerGlobalScope = js_sys::global().unchecked_into();
    if let Ok(text) = serde_json::to_string(said) {
        let _ = scope.post_message(&JsValue::from_str(&text));
    }
}

/// Hands the page `frame`'s picture, transferred: the worker keeps none.
fn post_preview(frame: u32, picture: web_sys::ImageBitmap) {
    let scope: web_sys::DedicatedWorkerGlobalScope = js_sys::global().unchecked_into();
    let message = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&message, &"preview".into(), &frame.into());
    let _ = js_sys::Reflect::set(&message, &"picture".into(), &picture);
    let _ = scope.post_message_with_transfer(&message, &js_sys::Array::of1(&picture));
}

/// Serves a page's film in this worker: what a host's worker script calls
/// once its module is loaded. `equip` makes, from the page's
/// [`Workers::context`], what the worker could not be sent.
pub fn serve<E, F>(equip: E)
where
    E: Fn(serde_json::Value) -> F + 'static,
    F: Future<Output = Result<Equipment, String>> + 'static,
{
    // A panic ends this worker's wasm: the page is told, and tries its
    // step again on another.
    std::panic::set_hook(Box::new(|info| {
        post(&FromWorker::Panicked(info.to_string()))
    }));
    let scope: web_sys::DedicatedWorkerGlobalScope = js_sys::global().unchecked_into();
    let (sender, mut heard) = mpsc::unbounded::<String>();
    let on_message =
        Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |e: web_sys::MessageEvent| {
            if let Some(text) = e.data().as_string() {
                let _ = sender.unbounded_send(text);
            }
        });
    scope.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    // The worker's whole life.
    on_message.forget();
    wasm_bindgen_futures::spawn_local(async move {
        let mut prepared: Option<Result<Prepared, String>> = None;
        while let Some(text) = heard.next().await {
            let asked: ToWorker = match serde_json::from_str(&text) {
                Ok(asked) => asked,
                Err(e) => {
                    post(&FromWorker::Done(Answer::Failed {
                        why: format!("not understood: {e}"),
                        lost: None,
                    }));
                    continue;
                }
            };
            let asked = match asked {
                ToWorker::Brief(brief) => {
                    prepared = Some(prepare(*brief, &equip).await);
                    continue;
                }
                step => step,
            };
            let answer = match (asked, &prepared) {
                (ToWorker::Brief(_), _) => continue,
                (_, None) => Answer::Failed {
                    why: "a step before the film's brief".into(),
                    lost: None,
                },
                (_, Some(Err(why))) => Answer::Failed {
                    why: why.clone(),
                    lost: None,
                },
                (ToWorker::Bake { pack, bound }, Some(Ok(p))) => match p.bake(pack, bound).await {
                    Ok(bytes) => Answer::Baked { bytes },
                    Err(why) => Answer::Failed { why, lost: None },
                },
                (ToWorker::Render { pack, part }, Some(Ok(p))) => {
                    match p.render(pack, part).await {
                        Ok(bytes) => Answer::Rendered { bytes },
                        Err((why, lost)) => Answer::Failed { why, lost },
                    }
                }
            };
            post(&FromWorker::Done(answer));
        }
    });
    post(&FromWorker::Ready);
}

/// A worker's film, built once from its brief.
struct Prepared {
    brief: Brief,
    film: SceneFilm,
    look: tuile_film::Look,
    views: Vec<BakedView>,
    ground: Ground,
    files: Opfs,
}

async fn prepare<E, F>(brief: Brief, equip: &E) -> Result<Prepared, String>
where
    E: Fn(serde_json::Value) -> F,
    F: Future<Output = Result<Equipment, String>>,
{
    let equipment = equip(brief.context.clone()).await?;
    let document = tuile_scene::from_json(&brief.document).map_err(|e| e.to_string())?;
    let hosted =
        crate::modules::hosted_with_modules(&document, equipment.hosted, &equipment.modules)
            .await?;
    let film = SceneFilm::of_hosted(&document, brief.fps, &hosted).map_err(|e| e.to_string())?;
    let film = match &brief.heights {
        Some(heights) => film.over_ground(heights).map_err(|e| e.to_string())?,
        None => film,
    };
    let viewport = [f64::from(brief.size[0]), f64::from(brief.size[1])];
    let views = film.views(viewport).map_err(|e| e.to_string())?;
    let files = Opfs::open(&directory(&brief.name))
        .await
        .map_err(|e| e.to_string())?;
    let look = look_of(&film, brief.atmosphere, brief.shadow, brief.night_ev)?;
    Ok(Prepared {
        brief,
        film,
        look,
        views,
        ground: equipment.ground,
        files,
    })
}

impl Prepared {
    fn viewport(&self) -> [f64; 2] {
        [f64::from(self.brief.size[0]), f64::from(self.brief.size[1])]
    }

    /// `pack`'s frames baked into its pack, kept under its key: its size.
    async fn bake(&self, pack: Stretch, bound: u64) -> Result<usize, String> {
        if pack.first == 0 || pack.first > pack.last || pack.last as usize > self.views.len() {
            return Err(format!("frames {pack} of a film of {}", self.views.len()));
        }
        // The bake is handed the film's every camera and sun, frame `n` the
        // `n - 1`th, and told which of them are its pack's: a pack's own
        // slice would put frame 451 past its 96 poses.
        let views = self.views.as_slice();
        let suns = views_suns(&self.film, self.views.len() as u32);
        let kept_tiles = match &self.ground.store {
            Some(_) => None,
            None => Some(Arc::new(
                OpfsKept::open(&format!("{}/tiles", directory(&self.brief.name))).await?,
            )),
        };
        let mut film = baked(
            &self.film,
            views,
            self.viewport(),
            (
                self.brief.terrain_layer.clone(),
                self.brief.imagery_layer.clone(),
            ),
            suns,
            tuile_bake::Cancel::new(),
        );
        film.frames = (pack.first, pack.last);
        film.release_beyond = Some(bound);
        let packed = bake_over(
            film,
            Over {
                sources: self.ground.sources.clone(),
                terrain: self.ground.terrain,
                imagery: self.ground.imagery,
                night: None,
                cache: kept_tiles.map(|kept| kept as Arc<dyn tuile_core::storage::ContentStore>),
            },
            bake_host(),
        )
        .await?;
        let bytes = packed.bytes.len();
        self.files
            .put(&keys().pack(pack), packed.bytes)
            .await
            .map_err(|e| e.to_string())?;
        Ok(bytes)
    }

    /// `part`'s frames rendered from `pack`'s pack, kept under its key: its
    /// size; or why not, and whether the GPU gave out.
    async fn render(&self, pack: Stretch, part: Stretch) -> Result<usize, (String, Option<Lost>)> {
        let plain = |e: String| (e, None);
        let name = &self.brief.name;
        let runs: Arc<dyn Objects> = Arc::new(self.files.clone());
        let under = format!("{}/cache", directory(name));
        let tiles_objects: Arc<dyn Objects> = match &self.ground.store {
            Some(store) => store.objects.clone(),
            None => {
                // A store of no layer, its layers kept beside it.
                let empty = Opfs::open(&format!("{}/store", directory(name)))
                    .await
                    .map_err(|e| plain(e.to_string()))?;
                empty
                    .put("catalog.json", br#"{"layers": []}"#.to_vec())
                    .await
                    .map_err(|e| plain(e.to_string()))?;
                Arc::new(empty)
            }
        };
        let packs = OpfsChunks::open(&format!("{under}/packs"))
            .await
            .map_err(plain)?;
        let tiles = OpfsChunks::open(&format!("{under}/tiles"))
            .await
            .map_err(plain)?;
        let kept = OpfsKept::open(&format!("{under}/kept"))
            .await
            .map_err(plain)?;
        let mut sources = Sources::over(
            runs.clone(),
            tiles_objects.clone(),
            Cache::with(runs.clone(), packs),
            Cache::with(tiles_objects, tiles),
            Arc::new(kept),
        )
        .await
        .map_err(|e| plain(e.to_string()))?;
        if self.ground.store.is_none() {
            let kept = Arc::new(
                OpfsKept::open(&format!("{}/tiles", directory(name)))
                    .await
                    .map_err(plain)?,
            );
            let mut layers = KeptTiles::new(kept).terrain(&self.brief.terrain_layer);
            if !self.brief.imagery_layer.is_empty() {
                layers = layers.imagery(&self.brief.imagery_layer, self.brief.geographic);
            }
            sources.store.tiles = sources.store.tiles.view().with_kept(Arc::new(layers));
        }
        let pack_key = keys().pack(pack);
        let film = Film::of(sources.packs.objects.as_ref(), &[pack_key.as_str()])
            .await
            .map_err(|e| plain(e.to_string()))?;
        let order = Order {
            frames: Some((part.first, part.last)),
            supersample: self.brief.supersample.clamp(1, 2),
            fps: self.brief.fps.round().max(1.0) as u32,
            // No grade is kept beside a page's packs.
            tone: Tone::Off,
            look: self.look,
            // A dated scene: each frame lit by its own instant, which its
            // overlays place ([`tuile_film::Overlays::light`]).
            clock: self.film.instant(1).map(|start_utc| tuile_tape::Clock {
                start_utc,
                seconds_per_frame: 0.0,
            }),
            ..Order::default()
        };
        let mut overlays = self.film.overlays(order.look);
        let gpu = webgpu().await.map_err(plain)?;
        let lost = watched(&gpu);
        let encoding = Encoding {
            video: self.brief.video.into(),
            bits_per_second: self.brief.bits_per_second,
            key_every: self.brief.key_every,
        };
        let preview = self
            .brief
            .preview
            .map(|preview| (preview, Rc::new(post_preview) as crate::part::Previewed));
        let rendered = render_part_previewed(
            gpu,
            &sources,
            &film,
            &order,
            encoding,
            &mut overlays,
            &mut Told,
            preview,
        )
        .await
        .map_err(|why| (why, gave_out(&lost)))?;
        if let Some(lost) = gave_out(&lost) {
            return Err(("the GPU gave out".into(), Some(lost)));
        }
        let bytes = rendered.mp4.len();
        self.files
            .put(&keys().segment(part), rendered.mp4)
            .await
            .map_err(|e| plain(e.to_string()))?;
        Ok(bytes)
    }
}

const OUT_OF_MEMORY: u8 = 1;
const DEVICE_LOST: u8 = 2;

/// Watches `gpu`'s device: an allocation refused, the device taken away.
/// Any other error the device does not catch still panics, as wgpu's own
/// handler does.
fn watched(gpu: &tuile_film_render::Gpu) -> Arc<AtomicU8> {
    let lost = Arc::new(AtomicU8::new(0));
    {
        let lost = lost.clone();
        gpu.device.set_device_lost_callback(move |reason, _| {
            if reason != wgpu::DeviceLostReason::Destroyed {
                lost.store(DEVICE_LOST, Ordering::Relaxed);
            }
        });
    }
    {
        let lost = lost.clone();
        gpu.device
            .on_uncaptured_error(Arc::new(move |error: wgpu::Error| match error {
                wgpu::Error::OutOfMemory { .. } => {
                    let _ = lost.compare_exchange(
                        0,
                        OUT_OF_MEMORY,
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                    );
                }
                other => panic!("the GPU: {other}"),
            }));
    }
    lost
}

fn gave_out(lost: &AtomicU8) -> Option<Lost> {
    match lost.load(Ordering::Relaxed) {
        OUT_OF_MEMORY => Some(Lost::OutOfMemory),
        DEVICE_LOST => Some(Lost::DeviceLost),
        _ => None,
    }
}

/// Tells the page each frame rendered.
struct Told;

impl Observer for Told {
    fn frame(&mut self, _: &FrameOut<'_>) {
        post(&FromWorker::Frame);
    }
}
