// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Where a module's bytes are found: in the host's stores before the
//! address the document gives, checked on the way in whoever gave them,
//! kept where they were looked for, and never fetched when the host has
//! its own implementation.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use bytes::Bytes;
use tuile_core::fetch::{FetchError, TileFetcher};
use tuile_module::store::{key, Directory, InMemory};
use tuile_module::{digest, ModuleStore, Modules, Unresolved};
use tuile_scene::brought::Module;
use tuile_scene::{
    from_yaml, PoseSignal, PoseSignalFactory, ResolvedScene, SignalFrame, SignalInit, SignalPose,
    Signals,
};
use url::Url;

/// A module whose eye sits `x` metres along the Earth's x axis, looking at
/// its centre: two values of `x` are two modules, with two digests.
fn module(x: f64) -> Vec<u8> {
    wat::parse_str(format!(
        r#"(module
  (memory (export "memory") 1)
  (func (export "tuile_alloc") (param i32) (result i32) (i32.const 1024))
  (func (export "tuile_init") (param i32 i32) (result i64) (i64.const 0))
  (func (export "tuile_at") (param f64) (result i32)
    (f64.store (i32.const 0) (f64.const {x}))
    (f64.store (i32.const 24) (f64.const -1))
    (f64.store (i32.const 64) (f64.const 1))
    (f64.store (i32.const 72) (f64.const 40))
    (f64.store (i32.const 80) (f64.const nan))
    (i32.const 0)))"#
    ))
    .unwrap()
}

/// A scene whose camera is the module of `digest`, at `url`.
fn scene(digest: &str) -> ResolvedScene {
    from_yaml(&format!(
        "scene: 0\n\
         time: {{ at: \"2026-06-21T06:00:00Z\", chapters: {{ end: 4 }} }}\n\
         define:\n  \
           rig: {{ module: {{ from: {{ url: \"https://example.org/rig.wasm\" }}, digest: \"{digest}\", implements: pose-signal }} }}\n\
         camera: {{ use: rig, until: end }}\n"
    ))
    .unwrap()
    .compile()
}

fn declared(scene: &ResolvedScene) -> Module {
    scene.signal_wanted().unwrap().clone()
}

/// An address that serves `bytes`, counting the fetches.
struct Served {
    bytes: Vec<u8>,
    fetches: AtomicUsize,
}

impl Served {
    fn of(bytes: Vec<u8>) -> Arc<Self> {
        Arc::new(Self {
            bytes,
            fetches: AtomicUsize::new(0),
        })
    }

    fn fetches(&self) -> usize {
        self.fetches.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl TileFetcher for Served {
    async fn fetch(&self, url: &Url) -> Result<Bytes, FetchError> {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        if url.as_str() == "https://example.org/rig.wasm" {
            Ok(Bytes::from(self.bytes.clone()))
        } else {
            Err(FetchError::NotFound(url.clone()))
        }
    }
}

fn holding(digest: &str, bytes: &[u8]) -> Arc<InMemory> {
    let store = Arc::new(InMemory::default());
    pollster::block_on(store.put(digest, Bytes::copy_from_slice(bytes))).unwrap();
    store
}

/// **A store that holds the module is asked before its address**, and the
/// address is never fetched.
#[test]
fn a_store_is_asked_before_the_address() {
    let bytes = module(7e6);
    let named = digest(&bytes);
    let served = Served::of(bytes.clone());
    let modules = Modules::default()
        .with_store(holding(&named, &bytes))
        .fetching_by(served.clone());
    let found = pollster::block_on(modules.resolve(&declared(&scene(&named)))).unwrap();
    assert_eq!(&found[..], &bytes[..]);
    assert_eq!(served.fetches(), 0);
}

/// **A store that holds other bytes under the digest is passed over**, the
/// next one's taken, and the right bytes put where the wrong ones were.
#[test]
fn other_bytes_under_the_digest_are_passed_over() {
    let (bytes, other) = (module(7e6), module(8e6));
    let named = digest(&bytes);
    let lying = holding(&named, &other);
    let modules = Modules::default()
        .with_store(lying.clone())
        .with_store(holding(&named, &bytes));
    let found = pollster::block_on(modules.resolve(&declared(&scene(&named)))).unwrap();
    assert_eq!(&found[..], &bytes[..]);
    let mended = pollster::block_on(lying.get(&named)).unwrap().unwrap();
    assert_eq!(&mended[..], &bytes[..]);
}

/// **A module fetched by its address is kept**, and fetched once.
#[test]
fn a_fetched_module_is_kept_and_fetched_once() {
    let bytes = module(7e6);
    let named = digest(&bytes);
    let served = Served::of(bytes.clone());
    let kept = Arc::new(InMemory::default());
    let modules = Modules::default()
        .with_store(kept.clone())
        .fetching_by(served.clone());
    let module = declared(&scene(&named));
    for _ in 0..3 {
        let found = pollster::block_on(modules.resolve(&module)).unwrap();
        assert_eq!(&found[..], &bytes[..]);
    }
    assert_eq!(served.fetches(), 1);
    assert_eq!(kept.len(), 1);
}

/// **An address that gives other bytes is refused**, and nothing is kept;
/// a module found nowhere says where it was looked for.
#[test]
fn other_bytes_at_the_address_are_refused() {
    let named = digest(&module(7e6));
    let kept = Arc::new(InMemory::default());
    let modules = Modules::default()
        .with_store(kept.clone())
        .fetching_by(Served::of(module(8e6)));
    match pollster::block_on(modules.resolve(&declared(&scene(&named)))) {
        Err(Unresolved::NotFound { digest, tried }) => {
            assert_eq!(digest, named);
            assert_eq!(tried.len(), 2, "{tried:?}");
            assert!(tried[0].contains("not held"), "{tried:?}");
            assert!(tried[1].contains("other bytes"), "{tried:?}");
        }
        other => panic!("{other:?}"),
    }
    assert!(kept.is_empty());
    let unfetched = Modules::default();
    let refused = pollster::block_on(unfetched.resolve(&declared(&scene(&named))));
    assert!(refused
        .unwrap_err()
        .to_string()
        .contains("fetches no module"));
}

/// **A module published is named by its digest**, and found by it with no
/// address fetched: sharing a module is putting its bytes where a host
/// looks.
#[test]
fn a_published_module_is_found_by_its_digest() {
    let bytes = module(7e6);
    let shared = Arc::new(InMemory::default());
    let publisher = Modules::default().with_store(shared.clone());
    let named = pollster::block_on(publisher.publish(&bytes)).unwrap();
    assert_eq!(named, digest(&bytes));
    let reader = Modules::default().with_store(shared);
    let found = pollster::block_on(reader.resolve(&declared(&scene(&named)))).unwrap();
    assert_eq!(&found[..], &bytes[..]);
    let nowhere = pollster::block_on(Modules::default().publish(&bytes));
    assert!(matches!(nowhere, Err(Unresolved::NotKept { .. })));
}

/// **A scene's camera module is made ready from its bytes**: the eye is
/// the one the module writes.
#[test]
fn the_camera_module_is_made_ready() {
    let bytes = module(7e6);
    let named = digest(&bytes);
    let compiled = scene(&named);
    let modules = Modules::default().with_store(holding(&named, &bytes));
    let signals = pollster::block_on(modules.signals(&compiled, Signals::default())).unwrap();
    let ready = compiled.with_signals(&signals, 30.0).unwrap();
    let camera = ready.view_at(1.0).unwrap().unwrap().camera();
    assert_eq!(camera.position.to_array(), [7e6, 0.0, 0.0]);
}

/// A host's own implementation: its eye 9e6 m out.
struct Native;

impl PoseSignal for Native {
    fn at(&self, _shown_s: f64) -> Result<SignalFrame, String> {
        Ok(SignalFrame {
            pose: SignalPose {
                eye_ecef: [9e6, 0.0, 0.0],
                forward: [-1.0, 0.0, 0.0],
                up: [0.0, 0.0, 1.0],
                fovy_deg: 40.0,
            },
            places: Default::default(),
            at_unix: None,
        })
    }
}

impl PoseSignalFactory for Native {
    fn init(&self, _init: &SignalInit) -> Result<Box<dyn PoseSignal>, String> {
        Ok(Box::new(Native))
    }
}

/// **A host's own implementation is taken first**: the module's bytes are
/// not looked for, nor fetched.
#[test]
fn a_hosts_own_implementation_is_taken_first() {
    let bytes = module(7e6);
    let named = digest(&bytes);
    let compiled = scene(&named);
    let served = Served::of(bytes);
    let modules = Modules::default().fetching_by(served.clone());
    let native = Signals::default().with(&named, Arc::new(Native));
    let signals = pollster::block_on(modules.signals(&compiled, native)).unwrap();
    assert_eq!(served.fetches(), 0);
    let ready = compiled.with_signals(&signals, 30.0).unwrap();
    let camera = ready.view_at(1.0).unwrap().unwrap().camera();
    assert_eq!(camera.position.to_array(), [9e6, 0.0, 0.0]);
}

/// **A directory keeps a module under its key**, whole, and gives it back.
#[test]
fn a_directory_keeps_a_module() {
    let bytes = module(7e6);
    let named = digest(&bytes);
    let dir = tempfile::tempdir().unwrap();
    let store = Directory(dir.path().to_path_buf());
    assert_eq!(pollster::block_on(store.get(&named)).unwrap(), None);
    pollster::block_on(store.put(&named, Bytes::from(bytes.clone()))).unwrap();
    let hex = named.strip_prefix("sha256:").unwrap();
    assert_eq!(key(&named), format!("modules/sha256/{hex}"));
    assert_eq!(std::fs::read(dir.path().join(key(&named))).unwrap(), bytes);
    let back = pollster::block_on(store.get(&named)).unwrap().unwrap();
    assert_eq!(&back[..], &bytes[..]);
}
