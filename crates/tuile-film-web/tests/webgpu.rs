// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The browser the film is proven in has WebGPU: an adapter, and a device
//! from it, drawn in software where there is no GPU.

#![cfg(target_arch = "wasm32")]

use js_sys::{Promise, Reflect};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use wasm_bindgen_test::{console_log, wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_browser);

fn call(on: &JsValue, method: &str) -> Promise {
    let f: js_sys::Function = Reflect::get(on, &method.into())
        .expect("a method")
        .dyn_into()
        .expect("a function");
    f.call0(on).expect("called").dyn_into().expect("a promise")
}

#[wasm_bindgen_test]
async fn the_browser_gives_a_webgpu_device() {
    let navigator = Reflect::get(&js_sys::global(), &"navigator".into()).expect("navigator");
    let gpu = Reflect::get(&navigator, &"gpu".into()).expect("navigator.gpu");
    assert!(!gpu.is_undefined(), "no navigator.gpu: WebGPU is off");
    let adapter = JsFuture::from(call(&gpu, "requestAdapter"))
        .await
        .expect("asked");
    assert!(!adapter.is_null(), "no WebGPU adapter");
    if let Ok(info) = Reflect::get(&adapter, &"info".into()) {
        let field = |name: &str| {
            Reflect::get(&info, &name.into())
                .ok()
                .and_then(|v| v.as_string())
                .unwrap_or_default()
        };
        console_log!(
            "adapter: vendor {:?}, architecture {:?}, device {:?}, description {:?}",
            field("vendor"),
            field("architecture"),
            field("device"),
            field("description")
        );
    }
    let device = JsFuture::from(call(&adapter, "requestDevice"))
        .await
        .expect("a device");
    assert!(!device.is_null());
}
