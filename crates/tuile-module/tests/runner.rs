// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A `pose-signal` module, written as WebAssembly text, run by the
//! interpreter: given the scene, read back at any second, refused when it
//! is not the module named, reaches out of its sandbox, or never ends.

#![allow(clippy::unwrap_used, clippy::panic)]

use std::sync::Arc;

use tuile_module::{digest, init_json, Fuel, ModuleError, WasmSignal};
use tuile_scene::{from_yaml, PoseSignalFactory, SignalInit, Signals};

/// The test module. Its eye flies out along the Earth's x axis, 100 m a
/// shown second from 1000 m above the equator, looking at the Earth's
/// centre with the z axis up, at 40° of field; its instant is ten scene
/// seconds a shown second after 1e9. It names two places: `mark`, at
/// `[t, 2t, 0]`, and `given`, at the length of the scene it was given and
/// its first byte. `$init` and `$at` are put into its two functions.
fn module(init: &str, at: &str, import: &str) -> Vec<u8> {
    let text = format!(
        r#"(module
  {import}
  (memory (export "memory") 1)
  (data (i32.const 0) "[\"mark\",\"given\"]")
  (data (i32.const 32) "no subject")
  (global $heap (mut i32) (i32.const 1024))
  (global $len (mut i32) (i32.const 0))
  (global $first (mut i32) (i32.const 0))
  (func (export "tuile_alloc") (param $n i32) (result i32)
    (local $p i32)
    (local.set $p (global.get $heap))
    (global.set $heap (i32.add (global.get $heap) (local.get $n)))
    (local.get $p))
  (func (export "tuile_init") (param $p i32) (param $n i32) (result i64)
    (global.set $len (local.get $n))
    (global.set $first (i32.load8_u (local.get $p)))
    {init}
    (i64.const 0))
  (func (export "tuile_places") (result i64) (i64.const 16))
  (func (export "tuile_at") (param $t f64) (result i32)
    {at}
    (f64.store (i32.const 512)
      (f64.add (f64.const 6379137) (f64.mul (f64.const 100) (local.get $t))))
    (f64.store (i32.const 520) (f64.const 0))
    (f64.store (i32.const 528) (f64.const 0))
    (f64.store (i32.const 536) (f64.const -1))
    (f64.store (i32.const 544) (f64.const 0))
    (f64.store (i32.const 552) (f64.const 0))
    (f64.store (i32.const 560) (f64.const 0))
    (f64.store (i32.const 568) (f64.const 0))
    (f64.store (i32.const 576) (f64.const 1))
    (f64.store (i32.const 584) (f64.const 40))
    (f64.store (i32.const 592)
      (f64.add (f64.const 1e9) (f64.mul (f64.const 10) (local.get $t))))
    (f64.store (i32.const 600) (local.get $t))
    (f64.store (i32.const 608) (f64.mul (f64.const 2) (local.get $t)))
    (f64.store (i32.const 616) (f64.const 0))
    (f64.store (i32.const 624) (f64.convert_i32_u (global.get $len)))
    (f64.store (i32.const 632) (f64.convert_i32_u (global.get $first)))
    (f64.store (i32.const 640) (f64.const 0))
    (i32.const 512)))"#
    );
    wat::parse_str(text).unwrap()
}

fn plain() -> Vec<u8> {
    module("", "", "")
}

fn init() -> SignalInit {
    let mut init = from_yaml(&document(&format!("sha256:{}", "0".repeat(64))))
        .unwrap()
        .compile()
        .signal
        .unwrap()
        .init;
    init.frame_rate = 30.0;
    init.frame_count = 721;
    init
}

/// A scene whose camera is the module of `digest`.
fn document(digest: &str) -> String {
    format!(
        "scene: 0\n\
         time: {{ at: \"2026-06-21T06:00:00Z\", chapters: {{ end: 24 }}, pace: {{ use: rig }} }}\n\
         define:\n  \
           route: {{ line: [[6.20, 45.80, 500], [6.21, 45.80, 600]] }}\n  \
           rig:\n    \
             module: {{ from: {{ url: \"https://example.org/rig.wasm\" }}, digest: \"{digest}\", implements: pose-signal, params: {{ passages: data, back_m: number }} }}\n\
         camera:\n  \
           use: rig\n  \
           with: {{ passages: [{{ at: 0.25, hold_s: 2 }}], back_m: 400 }}\n  \
           inputs: {{ subject: {{ ref: route }} }}\n  \
           until: end\n"
    )
}

/// **A module's picture is read back as it wrote it**, at any second and
/// in any order, and it was given the whole scene as JSON.
#[test]
fn a_module_gives_its_pictures_as_written() {
    let bytes = plain();
    let signal = WasmSignal::checked(&bytes, &digest(&bytes)).unwrap();
    let given = init();
    let running = signal.init(&given).unwrap();
    for t in [7.5, 0.0, 24.0, 1.0 / 30.0, 7.5] {
        let frame = running.at(t).unwrap();
        assert_eq!(frame.pose.eye_ecef, [6_379_137.0 + 100.0 * t, 0.0, 0.0]);
        assert_eq!(frame.pose.forward, [-1.0, 0.0, 0.0]);
        assert_eq!(frame.pose.up, [0.0, 0.0, 1.0]);
        assert_eq!(frame.pose.fovy_deg, 40.0);
        assert_eq!(frame.at_unix, Some(1e9 + 10.0 * t));
        assert_eq!(frame.places["mark"], [t, 2.0 * t, 0.0]);
        let json = init_json(&given).to_string();
        assert_eq!(frame.places["given"], [json.len() as f64, 123.0, 0.0]);
    }
    let json = init_json(&given);
    assert_eq!(json["frame_count"], 721);
    assert_eq!(json["params"]["back_m"], 400.0);
    assert_eq!(json["params"]["passages"][0]["hold_s"], 2.0);
    assert_eq!(json["inputs"]["subject"]["line"][1][2], 600.0);
    assert_eq!(json["chapters"]["end"], 24.0);
    assert!(json["at_unix"].is_number());
}

/// **The same bytes give the same pictures**, every time they are run.
#[test]
fn a_module_gives_the_same_pictures_each_run() {
    let bytes = plain();
    let a = WasmSignal::checked(&bytes, &digest(&bytes)).unwrap();
    let b = WasmSignal::checked(&bytes, &digest(&bytes)).unwrap();
    let (a, b) = (a.init(&init()).unwrap(), b.init(&init()).unwrap());
    for i in 0..721 {
        let t = f64::from(i) / 30.0;
        assert_eq!(a.at(t), b.at(t), "picture {i}");
    }
}

/// **A scene whose camera is the module draws from the eye it gives**,
/// registered under its digest like a native implementation, its clock
/// the module's.
#[test]
fn a_scene_draws_from_the_modules_eye() {
    let bytes = plain();
    let named = digest(&bytes);
    let scene = from_yaml(&document(&named)).unwrap().compile();
    let signal = Arc::new(WasmSignal::checked(&bytes, &named).unwrap());
    let ready = scene
        .with_signals(&Signals::default().with(&named, signal), 30.0)
        .unwrap();
    let camera = ready.view_at(2.0).unwrap().unwrap().camera();
    assert_eq!(camera.position.to_array(), [6_379_337.0, 0.0, 0.0]);
    assert_eq!(camera.direction.to_array(), [-1.0, 0.0, 0.0]);
    assert_eq!(camera.up.to_array(), [0.0, 0.0, 1.0]);
    assert!((camera.fovy - 40f64.to_radians()).abs() < 1e-15);
    let clocks = ready.clocks(2.0);
    let instant = clocks.at_unix.unwrap() + clocks.scene_s;
    assert!((instant - (1e9 + 20.0)).abs() < 1e-6, "{instant}");
}

/// **A module is refused** when its bytes are not those named, when it
/// imports anything, and when it refuses the scene, with its words.
#[test]
fn a_module_is_refused_by_what_it_is() {
    let bytes = plain();
    assert!(matches!(
        WasmSignal::checked(&bytes, "sha256:00"),
        Err(ModuleError::WrongDigest { .. })
    ));
    let reaching = module("", "", r#"(import "env" "clock" (func))"#);
    match WasmSignal::checked(&reaching, &digest(&reaching)) {
        Err(ModuleError::Imports(name)) => assert_eq!(name, "env.clock"),
        other => panic!("{:?}", other.err()),
    }
    let refusing = module("(return (i64.const 137438953482))", "", "");
    let signal = WasmSignal::checked(&refusing, &digest(&refusing)).unwrap();
    assert_eq!(signal.init(&init()).err().unwrap(), "no subject");
    assert!(WasmSignal::checked(b"not wasm", &digest(b"not wasm")).is_err());
}

/// **A module that never ends is stopped by its fuel**: at init, and on a
/// picture, refused, never a hang.
#[test]
fn a_module_that_never_ends_is_refused() {
    let fuel = Fuel {
        init: 1_000_000,
        per_picture: 1_000_000,
    };
    let forever = "(loop $again (br $again))";
    let at_init = WasmSignal::new(&module(forever, "", ""), fuel).unwrap();
    assert!(at_init.init(&init()).is_err());
    let at_picture = WasmSignal::new(&module("", forever, ""), fuel).unwrap();
    let running = at_picture.init(&init()).unwrap();
    assert!(running.at(1.0).is_err());
}

/// **What a module runs for takes no native stack**: its fuel is the only
/// thing a long run spends, so it is stopped on a small thread as on a
/// large one.
#[test]
fn a_long_run_takes_no_native_stack() {
    let fuel = Fuel {
        init: 20_000_000,
        per_picture: 1_000_000,
    };
    let forever = module("(loop $again (br $again))", "", "");
    let signal = WasmSignal::new(&forever, fuel).unwrap();
    let given = init();
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(move || assert!(signal.init(&given).is_err()))
        .unwrap()
        .join()
        .unwrap();
}
