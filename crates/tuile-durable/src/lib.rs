// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright lapoule.dev

//! A film's [`Steps`] driven by a durable workflow engine where the film is
//! made: every step that ends is written to a history — a SQLite file on a
//! machine ([`produce`]), the provider a page gives in a browser
//! ([`produce_in`]) — and a production asked again under the same name after
//! its process or its page ended picks up where the history stops — what
//! ended is not done again, what was under way is done again (the steps are
//! idempotent).
//!
//! The workflow is the film's: what every chunk needs, once; then each chunk
//! on its own — its pack baked, then its parts rendered from it, a chunk's
//! render waiting only for its own bake; a part whose render finds its pack
//! out of date has the pack baked anew and renders again, up to the stated
//! recoveries; then the join. At most the stated bakes and renders run at
//! once, whatever the number of chunks.
//!
//! The engine runs in the process or the page; no server, no network.

use std::fmt;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
#[cfg(not(target_arch = "wasm32"))]
use duroxide::providers::sqlite::SqliteProvider;
use duroxide::providers::Provider;
use duroxide::runtime::registry::ActivityRegistry;
use duroxide::runtime::{self, OrchestrationStatus, RuntimeOptions};
use duroxide::{
    ActivityContext, Client, MaybeSend, MaybeSync, OrchestrationContext, OrchestrationRegistry,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;
use tuile_film::make::{Ended, Failed, Retry, Steps, Try};
use tuile_film::parts::{Lane, Stretch};

// The system's services are reached through Objective-C, whose calls
// are unsafe: kept to that module, each with its reason.
#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
pub mod apple;
// A machine's executor dispatches the units; a page has none.
#[cfg(not(target_arch = "wasm32"))]
mod dispatcher;
pub mod history;
#[cfg(target_arch = "wasm32")]
pub mod indexed_db;

pub use history::{History, MemoryHistory};

#[cfg(not(target_arch = "wasm32"))]
pub use dispatcher::produce_dispatched;

const FILM: &str = "tuile-film";
const CHUNK: &str = "tuile-chunk";
const SHARED: &str = "tuile-shared";
const BAKE: &str = "tuile-bake";
const RENDER: &str = "tuile-render";
const JOIN: &str = "tuile-join";

/// A film whose steps end in a join: what [`produce`] drives.
///
/// `Send` and `Sync` on a machine; in a page, where steps hold the page's
/// handles, neither.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait Film: Steps + MaybeSend + MaybeSync + 'static {
    /// What the join makes.
    type Made: Serialize + DeserializeOwned + MaybeSend;

    /// The parts, made, joined into the film.
    async fn join(&self) -> Result<Self::Made, Unjoined>;
}

/// Why the join made no film.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unjoined {
    /// Parts it did not find, gone since they were made: they are made
    /// again — their packs baked if gone too — and the film joined again,
    /// up to [`Many::recoveries`].
    Missing(Vec<Stretch>),
    /// Anything else.
    Failed(String),
}

impl From<String> for Unjoined {
    fn from(why: String) -> Self {
        Unjoined::Failed(why)
    }
}

/// How many of each step at once, and how often one is tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Many {
    /// Bakes at once, at least one.
    pub bakes: usize,
    /// Renders at once, at least one: the GPUs a machine lends the film.
    pub renders: usize,
    /// Tries of a step that failed for a reason another try may not meet.
    pub tries: u32,
    /// Times a chunk's pack is baked anew for parts that found it out of date.
    pub recoveries: u32,
}

/// Where the engine keeps its history, and how often it looks.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub struct Engine<'a> {
    /// The SQLite file of the history; made when it is not there.
    pub history: &'a Path,
    /// The production's name: asked again under it, it resumes.
    pub instance: &'a str,
    /// How long the engine waits on its queues before it looks again.
    pub poll: Duration,
    /// How long a step's claim holds once its process is gone, before the
    /// step is run again by another; renewed while the step runs.
    pub claim: Duration,
}

/// A part the production gave up, and the reason its step gave.
///
/// The reason is what a step last said. It used to stop at the chunk's edge,
/// where a part that failed became a range of frames and nothing else, so a
/// film that gave up every part read the same whether its workers died, its
/// packs never baked, or it was never asked at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GivenUp {
    /// The frames of the part.
    pub frames: Stretch,
    /// Why, as the step said it. Empty when no step spoke: a part the join
    /// did not find has none to name.
    pub why: String,
}

impl GivenUp {
    /// A part given up for `why`.
    fn of(frames: Stretch, why: impl Into<String>) -> Self {
        Self {
            frames,
            why: why.into(),
        }
    }
}

impl fmt::Display for GivenUp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "frames {}-{}", self.frames.first, self.frames.last)?;
        if !self.why.is_empty() {
            write!(f, ": {}", self.why)?;
        }
        Ok(())
    }
}

/// Why a durable production made no film.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The history could not be opened or read.
    History(String),
    /// A step said to stop: nothing more is begun.
    Stopped(String),
    /// Parts were given up: their frames, and why each was.
    Missing(Vec<GivenUp>),
    /// What every chunk needs, or the join, failed.
    Failed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::History(why) => write!(f, "the history: {why}"),
            Error::Stopped(why) => write!(f, "stopped: {why}"),
            Error::Missing(parts) => {
                write!(f, "{} parts given up", parts.len())?;
                for (n, part) in parts.iter().enumerate() {
                    write!(f, "{} {part}", if n == 0 { ":" } else { ";" })?;
                }
                Ok(())
            }
            Error::Failed(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for Error {}

/// What the film's workflow is given: its chunks and its bounds.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Plan {
    chunks: Vec<Chunk>,
    frames: Stretch,
    many: Many,
}

/// One chunk: a pack and the parts rendered from it.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Chunk {
    pack: Stretch,
    parts: Vec<Stretch>,
    many: Many,
}

/// One try of a step, as an activity is given it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Asked {
    frames: Stretch,
    number: u32,
    renewing: bool,
}

impl From<Asked> for Try {
    fn from(asked: Asked) -> Self {
        Try {
            frames: asked.frames,
            number: asked.number,
            renewing: asked.renewing,
        }
    }
}

/// A render's try, with the pack it reads.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Rendered {
    asked: Asked,
    pack: serde_json::Value,
}

/// How an activity ended that gave nothing, as the workflow reads it.
#[derive(Debug, Clone, Serialize, Deserialize)]
enum Ending {
    Failed { why: String, retry: String },
    Stopped(String),
}

impl Ending {
    fn of<S: fmt::Display>(ended: Ended<S>) -> String {
        let ending = match ended {
            Ended::Failed(failed) => Ending::Failed {
                why: failed.why,
                retry: failed.retry.name().into(),
            },
            Ended::Stopped(why) => Ending::Stopped(why.to_string()),
        };
        serde_json::to_string(&ending).unwrap_or_default()
    }

    /// An activity's error: its own word, or the engine's, a failure worth
    /// another try.
    fn read(said: &str) -> Ended<String> {
        match serde_json::from_str(said) {
            Ok(Ending::Failed { why, retry }) => Ended::Failed(Failed {
                why,
                retry: Retry::named(&retry).unwrap_or(Retry::Same),
            }),
            Ok(Ending::Stopped(why)) => Ended::Stopped(why),
            Err(_) => Ended::Failed(Failed::once(said)),
        }
    }
}

/// What a chunk's workflow ends with.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ChunkEnd {
    missing: Vec<GivenUp>,
    stopped: Option<String>,
}

/// The production's name, and how often the engine looks: what
/// [`produce_in`] is given beside its history.
#[derive(Debug, Clone)]
pub struct Session<'a> {
    /// The production's name: asked again under it, it resumes.
    pub instance: &'a str,
    /// How long the engine waits on its queues before it looks again.
    pub poll: Duration,
    /// How long a step's claim holds once its process or page is gone,
    /// before the step is run again by another; renewed while the step runs.
    pub claim: Duration,
}

/// Produces the film `film` steps make, durably: its chunks `lanes`, all of
/// them `frames`, the bounds `many`; the history and the production's name
/// in `engine`. Asked again under the same name, it resumes from the
/// history and is given its plan from there, not from `lanes`.
#[cfg(not(target_arch = "wasm32"))]
pub async fn produce<F>(
    film: Arc<F>,
    lanes: Vec<Lane>,
    frames: Stretch,
    many: Many,
    engine: &Engine<'_>,
) -> Result<F::Made, Error>
where
    F: Film,
    F::Pack: Serialize + DeserializeOwned + Send + Sync,
    F::Stop: fmt::Display,
{
    let history = open(engine.history).await?;
    let session = Session {
        instance: engine.instance,
        poll: engine.poll,
        claim: engine.claim,
    };
    produce_in(history, film, lanes, frames, many, &session).await
}

/// [`produce`], its history kept by `history`: in a page, the provider the
/// page gives (its storage is the page's), on a machine any other.
pub async fn produce_in<F>(
    history: Arc<dyn Provider>,
    film: Arc<F>,
    lanes: Vec<Lane>,
    frames: Stretch,
    many: Many,
    session: &Session<'_>,
) -> Result<F::Made, Error>
where
    F: Film,
    F::Pack: Serialize + DeserializeOwned + MaybeSend + MaybeSync,
    F::Stop: fmt::Display,
{
    let options = RuntimeOptions {
        dispatcher_min_poll_interval: session.poll,
        orchestration_concurrency: lanes
            .len()
            .clamp(1, many.renders.max(1) + many.bakes.max(1)),
        // A step waiting for its turn holds a worker: one per bake and per
        // render at once, and one for what every chunk needs or the join.
        worker_concurrency: many.bakes.max(1) + many.renders.max(1) + 1,
        worker_lock_timeout: session.claim,
        ..RuntimeOptions::default()
    };
    let rt = runtime::Runtime::start_with_options(
        history.clone(),
        activities(film, many),
        workflows(),
        options,
    )
    .await;
    let client = Client::new(history);
    let ended = run(&client, session.instance, lanes, frames, many).await;
    rt.shutdown(None).await;
    ended
}

#[cfg(not(target_arch = "wasm32"))]
async fn open(path: &Path) -> Result<Arc<dyn Provider>, Error> {
    if !path.exists() {
        std::fs::File::create(path)
            .map_err(|e| Error::History(format!("{}: {e}", path.display())))?;
    }
    let url = format!("sqlite:{}", path.display());
    SqliteProvider::new(&url, None)
        .await
        .map(|provider| Arc::new(provider) as Arc<dyn Provider>)
        .map_err(|e| Error::History(e.to_string()))
}

async fn run<M: DeserializeOwned>(
    client: &Client,
    instance: &str,
    lanes: Vec<Lane>,
    frames: Stretch,
    many: Many,
) -> Result<M, Error> {
    let history = |e: duroxide::ClientError| Error::History(e.to_string());
    if let OrchestrationStatus::NotFound = client
        .get_orchestration_status(instance)
        .await
        .map_err(history)?
    {
        let plan = Plan {
            chunks: lanes
                .into_iter()
                .map(|lane| Chunk {
                    pack: lane.pack,
                    parts: lane.parts,
                    many,
                })
                .collect(),
            frames,
            many,
        };
        let input = serde_json::to_string(&plan).map_err(|e| Error::History(e.to_string()))?;
        client
            .start_orchestration(instance, FILM, input)
            .await
            .map_err(history)?;
    }
    loop {
        // A film takes as long as it takes: the wait is only how often the
        // history is read again.
        match client
            .wait_for_orchestration(instance, Duration::from_secs(3600))
            .await
        {
            Ok(OrchestrationStatus::Completed { output, .. }) => {
                return serde_json::from_str(&output).map_err(|e| Error::History(e.to_string()));
            }
            Ok(OrchestrationStatus::Failed { details, .. }) => {
                let said = details.display_message();
                return Err(serde_json::from_str::<FilmEnd>(strip(&said))
                    .map(Error::from)
                    .unwrap_or(Error::Failed(said)));
            }
            Ok(_) | Err(duroxide::ClientError::Timeout) => continue,
            Err(e) => return Err(history(e)),
        }
    }
}

/// The JSON a failed workflow's message carries, without what the engine
/// writes around it.
fn strip(said: &str) -> &str {
    match (said.find('{'), said.rfind('}')) {
        (Some(a), Some(b)) if a < b => &said[a..=b],
        _ => said,
    }
}

/// Why the film's workflow ended without a film.
#[derive(Debug, Clone, Serialize, Deserialize)]
enum FilmEnd {
    Stopped(String),
    Missing(Vec<GivenUp>),
    Failed(String),
}

impl From<FilmEnd> for Error {
    fn from(end: FilmEnd) -> Self {
        match end {
            FilmEnd::Stopped(why) => Error::Stopped(why),
            FilmEnd::Missing(parts) => Error::Missing(parts),
            FilmEnd::Failed(why) => Error::Failed(why),
        }
    }
}

fn film_end(end: FilmEnd) -> String {
    serde_json::to_string(&end).unwrap_or_default()
}

/// The activities: each a step of `film`, the bakes and renders each held
/// to their number at once.
fn activities<F>(film: Arc<F>, many: Many) -> ActivityRegistry
where
    F: Film,
    F::Pack: Serialize + DeserializeOwned + MaybeSend + MaybeSync,
    F::Stop: fmt::Display,
{
    let bakes = Arc::new(Semaphore::new(many.bakes.max(1)));
    let renders = Arc::new(Semaphore::new(many.renders.max(1)));
    let (shared, bake, render, join) = (film.clone(), film.clone(), film.clone(), film);
    ActivityRegistry::builder()
        .register(SHARED, move |_: ActivityContext, input: String| {
            let film = shared.clone();
            async move {
                let asked: Asked = decode(&input)?;
                film.shared(asked.into())
                    .await
                    .map(|()| String::new())
                    .map_err(Ending::of)
            }
        })
        .register(BAKE, move |_: ActivityContext, input: String| {
            let (film, bakes) = (bake.clone(), bakes.clone());
            async move {
                let asked: Asked = decode(&input)?;
                let _turn = bakes.acquire_owned().await.map_err(|e| e.to_string())?;
                let pack = film.bake(asked.into()).await.map_err(Ending::of)?;
                serde_json::to_string(&pack).map_err(|e| e.to_string())
            }
        })
        .register(RENDER, move |_: ActivityContext, input: String| {
            let (film, renders) = (render.clone(), renders.clone());
            async move {
                let rendered: Rendered = decode(&input)?;
                let pack: F::Pack =
                    serde_json::from_value(rendered.pack).map_err(|e| e.to_string())?;
                let _turn = renders.acquire_owned().await.map_err(|e| e.to_string())?;
                film.render(rendered.asked.into(), &pack)
                    .await
                    .map(|_| String::new())
                    .map_err(Ending::of)
            }
        })
        .register(JOIN, move |_: ActivityContext, _: String| {
            let film = join.clone();
            async move {
                let made = film
                    .join()
                    .await
                    .map_err(|unjoined| serde_json::to_string(&unjoined).unwrap_or_default())?;
                serde_json::to_string(&made).map_err(|e| e.to_string())
            }
        })
        .build()
}

fn decode<T: DeserializeOwned>(input: &str) -> Result<T, String> {
    serde_json::from_str(input).map_err(|e| format!("{input}: {e}"))
}

fn workflows() -> OrchestrationRegistry {
    OrchestrationRegistry::builder()
        .register(FILM, |ctx: OrchestrationContext, input: String| async move {
            film_workflow(ctx, input).await
        })
        .register(CHUNK, |ctx: OrchestrationContext, input: String| async move {
            chunk_workflow(ctx, input).await
        })
        .build()
}

/// What every chunk needs, once; every chunk on its own; then the join.
async fn film_workflow(ctx: OrchestrationContext, input: String) -> Result<String, String> {
    let plan: Plan = decode(&input)?;
    let asked = Asked {
        frames: plan.frames,
        number: 1,
        renewing: false,
    };
    if let Err(ended) = tried(&ctx, SHARED, asked, plan.many.tries, |a| encode(&a)).await {
        return Err(film_end(match ended {
            Ended::Stopped(why) => FilmEnd::Stopped(why),
            Ended::Failed(failed) => {
                FilmEnd::Failed(format!("what every chunk needs: {}", failed.why))
            }
        }));
    }
    chunks_made(&ctx, &plan.chunks).await?;
    // Parts the join finds gone are made again, then the film joined again.
    let mut remade = 0;
    loop {
        let said = match ctx.schedule_activity(JOIN, String::new()).await {
            Ok(made) => return Ok(made),
            Err(said) => said,
        };
        match serde_json::from_str::<Unjoined>(strip(&said)) {
            Ok(Unjoined::Missing(gone)) if remade < plan.many.recoveries && !gone.is_empty() => {
                remade += 1;
                chunks_made(&ctx, &of_parts(&plan.chunks, &gone)).await?;
            }
            Ok(Unjoined::Missing(gone)) => {
                let gone = gone
                    .into_iter()
                    .map(|part| GivenUp::of(part, "the join did not find it"))
                    .collect();
                return Err(film_end(FilmEnd::Missing(gone)));
            }
            Ok(Unjoined::Failed(why)) => {
                return Err(film_end(FilmEnd::Failed(format!("the join: {why}"))))
            }
            Err(_) => return Err(film_end(FilmEnd::Failed(format!("the join: {said}")))),
        }
    }
}

/// Every chunk of `chunks` made, each on its own; a chunk told to stop, or
/// parts given up, end the film.
async fn chunks_made(ctx: &OrchestrationContext, chunks: &[Chunk]) -> Result<(), String> {
    let made = chunks
        .iter()
        .map(|chunk| ctx.schedule_sub_orchestration(CHUNK, encode(chunk)))
        .collect();
    let mut missing = Vec::new();
    for ended in ctx.join(made).await {
        let end: ChunkEnd = decode(&ended?)?;
        if let Some(why) = end.stopped {
            return Err(film_end(FilmEnd::Stopped(why)));
        }
        missing.extend(end.missing);
    }
    if !missing.is_empty() {
        missing.sort_by(|a, b| a.frames.cmp(&b.frames));
        return Err(film_end(FilmEnd::Missing(missing)));
    }
    Ok(())
}

/// The chunks of `chunks` that hold parts of `parts`, with those parts only.
fn of_parts(chunks: &[Chunk], parts: &[Stretch]) -> Vec<Chunk> {
    chunks
        .iter()
        .filter_map(|chunk| {
            let parts: Vec<Stretch> = chunk
                .parts
                .iter()
                .filter(|part| parts.contains(part))
                .copied()
                .collect();
            (!parts.is_empty()).then_some(Chunk {
                pack: chunk.pack,
                parts,
                many: chunk.many,
            })
        })
        .collect()
}

/// A chunk: its pack, then its parts from it; the parts that find the pack
/// out of date have it baked anew, together, and render again.
async fn chunk_workflow(ctx: OrchestrationContext, input: String) -> Result<String, String> {
    let chunk: Chunk = decode(&input)?;
    let many = chunk.many;
    let mut end = ChunkEnd::default();
    let mut pending = chunk.parts.clone();
    let mut renewing = false;
    let mut recovered = 0;
    loop {
        let bake = Asked {
            frames: chunk.pack,
            number: 1,
            renewing,
        };
        let pack = match tried(&ctx, BAKE, bake, many.tries, |a| encode(&a)).await {
            Ok(pack) => pack,
            Err(Ended::Stopped(why)) => {
                end.stopped = Some(why);
                return Ok(encode(&end));
            }
            Err(Ended::Failed(failed)) => {
                let why = format!("its pack: {}", failed.why);
                end.missing
                    .extend(pending.iter().map(|&part| GivenUp::of(part, why.clone())));
                return Ok(encode(&end));
            }
        };
        let pack: serde_json::Value = decode(&pack)?;
        let renders = pending
            .iter()
            .map(|&part| {
                let pack = pack.clone();
                let asked = Asked {
                    frames: part,
                    number: 1,
                    renewing,
                };
                let ctx = ctx.clone();
                async move {
                    let ended = tried(&ctx, RENDER, asked, many.tries, move |asked| {
                        encode(&Rendered {
                            asked,
                            pack: pack.clone(),
                        })
                    })
                    .await;
                    (part, ended)
                }
            })
            .collect();
        let mut stale = Vec::new();
        for (part, ended) in ctx.join(renders).await {
            match ended {
                Ok(_) => {}
                Err(Ended::Stopped(why)) => end.stopped = Some(why),
                Err(Ended::Failed(Failed {
                    retry: Retry::Baked,
                    ..
                })) if recovered < many.recoveries => stale.push(part),
                Err(Ended::Failed(failed)) => end.missing.push(GivenUp::of(part, failed.why)),
            }
        }
        if end.stopped.is_some() || stale.is_empty() {
            return Ok(encode(&end));
        }
        recovered += 1;
        renewing = true;
        pending = stale;
    }
}

/// `activity` tried up to `tries` times while it fails for a reason another
/// try may not meet; its input for each try from `input`.
async fn tried(
    ctx: &OrchestrationContext,
    activity: &str,
    first: Asked,
    tries: u32,
    input: impl Fn(Asked) -> String,
) -> Result<String, Ended<String>> {
    let mut asked = first;
    loop {
        match ctx.schedule_activity(activity, input(asked)).await {
            Ok(out) => return Ok(out),
            Err(said) => match Ending::read(&said) {
                Ended::Failed(failed)
                    if failed.retry == Retry::Same && asked.number < tries.max(1) =>
                {
                    asked.number += 1;
                }
                ended => return Err(ended),
            },
        }
    }
}

fn encode<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}
