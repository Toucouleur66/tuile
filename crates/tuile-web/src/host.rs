// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What a browser lends a geometry server, or a bake, that starts no thread
//! and reads no clock: the time, a pause its messages come in through, and a
//! wait. Whoever runs one, on the page or in a worker, gives it these beside
//! the decode workers ([`crate::decode::WebDecode`]).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use tuile_core::budget::Micros;
use tuile_core::runtime::{Clock, Pause};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

/// A session's clock: `performance.now()`, from now. The core's default on
/// wasm counts steps, not time: a budget timing its loads out on it would
/// cancel them by the number of steps they took.
pub fn clock() -> Clock {
    let origin = web_time::Instant::now();
    Arc::new(move || {
        let spent = origin.elapsed().as_micros();
        Micros(u64::try_from(spent).unwrap_or(u64::MAX))
    })
}

/// A pause of one turn of the event loop: a macrotask, so the messages, the
/// frame and the input queued behind a burst of work are served before it
/// goes on. A promise alone would not do: its continuation is a microtask,
/// which runs before them.
pub fn breathe() -> Pause {
    after(Duration::ZERO)
}

/// Done once `wait` has passed. The timer is started now and stopped when
/// the pause is let go: a film's frames each bound their own time, and leave
/// nothing behind for having ended before it.
pub fn after(wait: Duration) -> Pause {
    let timer = Timer(Rc::default());
    let started = Rc::clone(&timer.0);
    let promise = js_sys::Promise::new(&mut |resolve, _| {
        started.set(set_timeout(&resolve, millis(wait)));
    });
    Box::pin(async move {
        let _stopped_with_this = timer;
        let _ = JsFuture::from(promise).await;
    })
}

/// A browser's timer, stopped when dropped.
struct Timer(Rc<Cell<Option<i32>>>);

impl Drop for Timer {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            clear_timeout(handle);
        }
    }
}

/// A wait as the browser's timers take one: whole milliseconds, a longer one
/// than they can hold being the longest they can.
fn millis(wait: Duration) -> i32 {
    i32::try_from(wait.as_millis()).unwrap_or(i32::MAX)
}

/// A timer on whichever global this runs under: the page's or a worker's.
/// None when it has neither.
pub(crate) fn set_timeout(callback: &js_sys::Function, millis: i32) -> Option<i32> {
    let global = js_sys::global();
    if let Some(window) = global.dyn_ref::<web_sys::Window>() {
        return window
            .set_timeout_with_callback_and_timeout_and_arguments_0(callback, millis)
            .ok();
    }
    global
        .dyn_ref::<web_sys::WorkerGlobalScope>()?
        .set_timeout_with_callback_and_timeout_and_arguments_0(callback, millis)
        .ok()
}

pub(crate) fn clear_timeout(handle: i32) {
    let global = js_sys::global();
    if let Some(window) = global.dyn_ref::<web_sys::Window>() {
        window.clear_timeout_with_handle(handle);
    } else if let Some(worker) = global.dyn_ref::<web_sys::WorkerGlobalScope>() {
        worker.clear_timeout_with_handle(handle);
    }
}
