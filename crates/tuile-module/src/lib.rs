// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Runs an author's module of a scene document: WebAssembly, in a sandbox,
//! metered by fuel, deterministic, the same code in a window, a page and a
//! film (design §5b, road 3).
//!
//! A module that implements `pose-signal` is made a
//! [`tuile_scene::PoseSignalFactory`] by [`WasmSignal`], registered under its
//! digest like a native implementation:
//!
//! ```no_run
//! # fn bytes() -> Vec<u8> { Vec::new() }
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! use std::sync::Arc;
//! let bytes = bytes();
//! let digest = tuile_module::digest(&bytes);
//! let signal = tuile_module::WasmSignal::checked(&bytes, &digest)?;
//! let signals = tuile_scene::Signals::default().with(&digest, Arc::new(signal));
//! # Ok(()) }
//! ```
//!
//! # The interface a module implements
//!
//! Core WebAssembly, no WASI, **no import**: a module sees nothing of the
//! world but what it is given. Every number is little-endian.
//!
//! | export | type | what |
//! |---|---|---|
//! | `memory` | memory | where everything below is read and written |
//! | `tuile_alloc` | `(len: i32) -> i32` | room for `len` bytes, the host writes there |
//! | `tuile_init` | `(ptr: i32, len: i32) -> i64` | the scene's [`init_json`] (UTF-8 JSON) at `ptr`; `0`, or a refusal: `ptr << 32 \| len` of UTF-8 text |
//! | `tuile_at` | `(shown_s: f64) -> i32` | where the picture at `shown_s` is: `f64`s, the eye's Earth-centred `x, y, z`, the line of sight's, the up's, the vertical field in degrees, the scene's instant in Unix seconds (NaN: none), then `lon, lat, height_m` of each named place |
//! | `tuile_places` | `() -> i64`, optional | the names of those places: `ptr << 32 \| len` of a UTF-8 JSON list of strings |
//!
//! Its bytes are found by their digest, in the stores a host keeps before
//! the address the document gives, and checked on the way in
//! ([`Modules`]).
//!
//! `tuile_init` runs once and may compute the whole film; `tuile_at` is then
//! asked for any second, in any order: it must give picture `i` at
//! `i / frame_rate`, and give it alike whenever it is asked.

use std::sync::Mutex;

pub mod store;

pub use store::{ModuleStore, Modules, Unresolved};

use serde_json::{json, Map, Value};
use sha2::{Digest as _, Sha256};
use tuile_scene::{
    PoseSignal, PoseSignalFactory, SignalFrame, SignalInit, SignalInput, SignalPose,
};
use wasmi::{Config, Engine, Instance, Linker, Memory, Module, Store, TypedFunc};

/// `sha256:` and the lowercase hexadecimal SHA-256 of `bytes`: the digest a
/// document names a module by.
pub fn digest(bytes: &[u8]) -> String {
    let hex: String = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256:{hex}")
}

/// The fuel a module may burn: about one unit an instruction. A call that
/// runs out is a refusal, never a hang.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fuel {
    /// For `tuile_init`, which may compute the whole film.
    pub init: u64,
    /// For each `tuile_at`.
    pub per_picture: u64,
}

impl Default for Fuel {
    /// Room for a film planned at init — some tens of billions of
    /// instructions, minutes of the interpreter at most — and a picture
    /// read back in well under a frame.
    fn default() -> Self {
        Self {
            init: 50_000_000_000,
            per_picture: 50_000_000,
        }
    }
}

/// Why a module is not run.
#[derive(Debug, thiserror::Error)]
pub enum ModuleError {
    #[error("the module's bytes are {found}, and the document names {named}")]
    WrongDigest { named: String, found: String },
    #[error("the module is not WebAssembly this runner takes: {0}")]
    Invalid(String),
    #[error("the module imports `{0}`: a module of this version imports nothing")]
    Imports(String),
    #[error("the module exports no `{0}` of the interface")]
    Missing(&'static str),
}

/// A `pose-signal` module, compiled once, made ready for any number of
/// scenes.
pub struct WasmSignal {
    engine: Engine,
    module: Module,
    fuel: Fuel,
}

impl WasmSignal {
    /// The module of `bytes`, checked against the `digest` the document
    /// names it by.
    pub fn checked(bytes: &[u8], digest: &str) -> Result<Self, ModuleError> {
        let found = self::digest(bytes);
        if found != digest {
            return Err(ModuleError::WrongDigest {
                named: digest.to_owned(),
                found,
            });
        }
        Self::new(bytes, Fuel::default())
    }

    /// The module of `bytes`, metered by `fuel`.
    pub fn new(bytes: &[u8], fuel: Fuel) -> Result<Self, ModuleError> {
        let mut config = Config::default();
        config.consume_fuel(true);
        let engine = Engine::new(&config);
        let module =
            Module::new(&engine, bytes).map_err(|e| ModuleError::Invalid(e.to_string()))?;
        if let Some(import) = module.imports().next() {
            return Err(ModuleError::Imports(format!(
                "{}.{}",
                import.module(),
                import.name()
            )));
        }
        Ok(Self {
            engine,
            module,
            fuel,
        })
    }
}

/// The JSON a module's `tuile_init` is given: `params`, `inputs` (each
/// `{ line: [[lon, lat, h], …] }`, `{ timed: { points, timed } }` with
/// `timed` as the document writes it, or `{ place: [lon, lat, h] }`),
/// `frame_rate`, `frame_count`, `length_s`, `chapters` and `at_unix`
/// (`null` for a live scene).
pub fn init_json(init: &SignalInit) -> Value {
    let inputs: Map<String, Value> = init
        .inputs
        .iter()
        .map(|(name, input)| {
            let value = match input {
                SignalInput::Line { points } => json!({ "line": points }),
                SignalInput::Timed { points, timed } => {
                    json!({ "timed": { "points": points, "timed": timed } })
                }
                SignalInput::Place(at) => json!({ "place": at }),
            };
            (name.clone(), value)
        })
        .collect();
    json!({
        "params": init.params,
        "inputs": inputs,
        "frame_rate": init.frame_rate,
        "frame_count": init.frame_count,
        "length_s": init.length_s,
        "chapters": init.chapters,
        "at_unix": init.at_unix,
    })
}

/// The numbers of a picture before its places: eye, line of sight, up,
/// the field of view and the instant.
const PICTURE_NUMBERS: usize = 11;

/// A module made ready for one scene.
struct Running {
    inner: Mutex<Instanced>,
    places: Vec<String>,
    per_picture: u64,
}

struct Instanced {
    store: Store<()>,
    memory: Memory,
    at: TypedFunc<f64, i32>,
}

/// `ptr << 32 | len`, split.
fn span(packed: i64) -> (usize, usize) {
    let packed = packed as u64;
    ((packed >> 32) as usize, (packed & 0xffff_ffff) as usize)
}

fn text(store: &Store<()>, memory: &Memory, packed: i64) -> Result<String, String> {
    let (ptr, len) = span(packed);
    let mut bytes = vec![0; len];
    memory
        .read(store, ptr, &mut bytes)
        .map_err(|e| format!("the module's text is out of its memory: {e}"))?;
    String::from_utf8(bytes).map_err(|_| "the module's text is not UTF-8".to_owned())
}

impl PoseSignalFactory for WasmSignal {
    fn init(&self, init: &SignalInit) -> Result<Box<dyn PoseSignal>, String> {
        let mut store = Store::new(&self.engine, ());
        let fuel = |store: &mut Store<()>, units: u64| {
            store
                .set_fuel(units)
                .map_err(|e| format!("the module cannot be metered: {e}"))
        };
        fuel(&mut store, self.fuel.init)?;
        let linker = Linker::<()>::new(&self.engine);
        let instance: Instance = linker
            .instantiate_and_start(&mut store, &self.module)
            .map_err(|e| format!("the module does not start: {e}"))?;
        let memory = instance
            .get_memory(&store, "memory")
            .ok_or_else(|| ModuleError::Missing("memory").to_string())?;
        let typed = |name: &'static str| ModuleError::Missing(name).to_string();
        let alloc = instance
            .get_typed_func::<i32, i32>(&store, "tuile_alloc")
            .map_err(|_| typed("tuile_alloc"))?;
        let start = instance
            .get_typed_func::<(i32, i32), i64>(&store, "tuile_init")
            .map_err(|_| typed("tuile_init"))?;
        let at = instance
            .get_typed_func::<f64, i32>(&store, "tuile_at")
            .map_err(|_| typed("tuile_at"))?;
        let given = init_json(init).to_string().into_bytes();
        let len = i32::try_from(given.len()).map_err(|_| "the scene is too large".to_owned())?;
        let ptr = alloc
            .call(&mut store, len)
            .map_err(|e| format!("tuile_alloc: {e}"))?;
        memory
            .write(&mut store, ptr as u32 as usize, &given)
            .map_err(|e| format!("tuile_alloc gave no room: {e}"))?;
        let refused = start
            .call(&mut store, (ptr, len))
            .map_err(|e| format!("tuile_init: {e}"))?;
        if refused != 0 {
            return Err(text(&store, &memory, refused)?);
        }
        let places = match instance.get_typed_func::<(), i64>(&store, "tuile_places") {
            Ok(names) => {
                let packed = names
                    .call(&mut store, ())
                    .map_err(|e| format!("tuile_places: {e}"))?;
                serde_json::from_str(&text(&store, &memory, packed)?)
                    .map_err(|e| format!("tuile_places is no list of names: {e}"))?
            }
            Err(_) => Vec::new(),
        };
        Ok(Box::new(Running {
            inner: Mutex::new(Instanced { store, memory, at }),
            places,
            per_picture: self.fuel.per_picture,
        }))
    }
}

impl Running {
    fn picture(&self, shown_s: f64) -> Result<SignalFrame, String> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| "the module failed an earlier picture".to_owned())?;
        let Instanced { store, memory, at } = &mut *guard;
        store
            .set_fuel(self.per_picture)
            .map_err(|e| e.to_string())?;
        let ptr = at.call(&mut *store, shown_s).map_err(|e| e.to_string())? as u32 as usize;
        let count = PICTURE_NUMBERS + 3 * self.places.len();
        let mut bytes = vec![0u8; count * 8];
        memory
            .read(&*store, ptr, &mut bytes)
            .map_err(|e| e.to_string())?;
        let (words, _) = bytes.as_chunks::<8>();
        let numbers: Vec<f64> = words.iter().map(|b| f64::from_le_bytes(*b)).collect();
        let three = |i: usize| [numbers[i], numbers[i + 1], numbers[i + 2]];
        Ok(SignalFrame {
            pose: SignalPose {
                eye_ecef: three(0),
                forward: three(3),
                up: three(6),
                fovy_deg: numbers[9],
            },
            places: self
                .places
                .iter()
                .enumerate()
                .map(|(i, name)| (name.clone(), three(PICTURE_NUMBERS + 3 * i)))
                .collect(),
            at_unix: Some(numbers[10]).filter(|x| !x.is_nan()),
        })
    }
}

impl PoseSignal for Running {
    fn at(&self, shown_s: f64) -> Result<SignalFrame, String> {
        self.picture(shown_s)
    }
}
