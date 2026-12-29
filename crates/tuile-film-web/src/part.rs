// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A part of a film rendered in a page: the renderer every host makes a film
//! with ([`tuile_film_render::render_on`]), on the page's WebGPU device, its
//! pictures encoded by WebCodecs into the MP4 a farm's part is.
//!
//! ```text
//!   packs, tile store (Objects) ──▶ render_on(Device::Given) ──▶ WebCodecs sink ──▶ MP4
//! ```
//!
//! The render waits for each picture to come back from the GPU before it
//! hands it to the sink, and the encoder runs on the browser's own threads
//! meanwhile: that wait is what paces the encoder, which the sink, called
//! without an `await`, cannot.

use tuile_film::Overlays;
use tuile_film_render::render::Done;
use tuile_film_render::{render_on, Device, Error, Film, Gpu, Observer, Order, Sink, Sources};

use crate::webcodecs::{Encoder, Settings, Video};

/// How a part's pictures are encoded; their size and rate are the render's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Encoding {
    pub video: Video,
    pub bits_per_second: f64,
    /// A key frame every so many frames; a part's first frame is one.
    pub key_every: u32,
}

/// A part rendered.
pub struct Rendered {
    /// The part, as a farm writes one.
    pub mp4: Vec<u8>,
    /// Each picture's mean luma, 0 to 255, as encoded: what a test reads
    /// to know that a part shows ground and not a black screen.
    pub luma: Vec<f32>,
    /// What the render did.
    pub done: Done,
}

/// The page's WebGPU device, of all its adapter's limits: what a part is
/// drawn on. Refused where the browser has no WebGPU.
pub async fn webgpu() -> Result<Gpu, String> {
    adapter_info_says_fallback();
    let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::BROWSER_WEBGPU;
    let instance = wgpu::Instance::new(descriptor);
    let adapter = instance
        .request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            force_fallback_adapter: false,
            compatible_surface: None,
            apply_limit_buckets: false,
        })
        .await
        .map_err(|e| format!("no WebGPU adapter: {e}"))?;
    Gpu::of(&adapter).await.map_err(|e| e.to_string())
}

/// What a browser's `GPUAdapterInfo` may lack that the WebGPU bindings
/// read as present, and what it is said to be then: an absent one fails the
/// adapter's every description. Chromium before 136 has no
/// `isFallbackAdapter`, before 134 no subgroup sizes; the sizes said are
/// the widest WebGPU allows (4 to 128), which promise no subgroup size.
const ADAPTER_INFO_DEFAULTS: [(&str, &str); 3] = [
    ("isFallbackAdapter", "return false"),
    ("subgroupMinSize", "return 4"),
    ("subgroupMaxSize", "return 128"),
];

/// A browser's `GPUAdapterInfo` is given a getter for each member of
/// [`ADAPTER_INFO_DEFAULTS`] it lacks; one it has, it keeps.
fn adapter_info_says_fallback() {
    use wasm_bindgen::JsCast;
    let global = js_sys::global();
    let Ok(class) = js_sys::Reflect::get(&global, &"GPUAdapterInfo".into()) else {
        return;
    };
    let Ok(prototype) = js_sys::Reflect::get(&class, &"prototype".into()) else {
        return;
    };
    let Some(prototype) = prototype.dyn_ref::<js_sys::Object>() else {
        return;
    };
    for (member, body) in ADAPTER_INFO_DEFAULTS {
        if js_sys::Reflect::has(prototype, &member.into()).unwrap_or(true) {
            continue;
        }
        let property = js_sys::Object::new();
        let getter = js_sys::Function::new_no_args(body);
        let _ = js_sys::Reflect::set(&property, &"get".into(), &getter);
        js_sys::Object::define_property(prototype, &member.into(), &property);
    }
}

/// Renders `film` as `order` says on `gpu`, its pictures encoded as
/// `encoding` says: the part's MP4.
pub async fn render_part(
    gpu: Gpu,
    sources: &Sources,
    film: &Film,
    order: &Order,
    encoding: Encoding,
    overlays: &mut dyn Overlays,
    observer: &mut dyn Observer,
) -> Result<Rendered, String> {
    let mut sink = WebCodecs::new(encoding);
    let done = render_on(
        Device::Given(Box::new(gpu)),
        sources,
        film,
        order,
        overlays,
        &mut sink,
        observer,
    )
    .await
    .map_err(|e| e.to_string())?;
    let encoder = sink
        .encoder
        .take()
        .ok_or_else(|| "the render opened no picture".to_string())?;
    let mp4 = encoder.finish().await?;
    Ok(Rendered {
        mp4,
        luma: sink.luma,
        done,
    })
}

/// The render's pictures, as I420, into a WebCodecs encoder opened at the
/// size the render says.
pub struct WebCodecs {
    encoding: Encoding,
    encoder: Option<Encoder>,
    /// The luma plane's size.
    plane: usize,
    luma: Vec<f32>,
}

impl WebCodecs {
    pub fn new(encoding: Encoding) -> Self {
        Self {
            encoding,
            encoder: None,
            plane: 0,
            luma: Vec::new(),
        }
    }
}

impl Sink for WebCodecs {
    fn open(&mut self, width: u32, height: u32, fps: u32) -> Result<(), Error> {
        let settings = Settings {
            video: self.encoding.video,
            width,
            height,
            fps,
            bits_per_second: self.encoding.bits_per_second,
            key_every: self.encoding.key_every,
        };
        self.encoder = Some(Encoder::open(settings)?);
        self.plane = width as usize * height as usize;
        Ok(())
    }

    fn wants_i420(&self) -> bool {
        true
    }

    fn wants_rgba(&self) -> bool {
        false
    }

    fn picture(&mut self, _: u32, _: u32, _: &[u8], i420: &[u8]) -> Result<(), Error> {
        let encoder = self
            .encoder
            .as_mut()
            .ok_or("a picture before the sink was opened")?;
        encoder.enqueue_i420(i420)?;
        let luma = i420.get(..self.plane).unwrap_or_default();
        let sum: u64 = luma.iter().map(|&y| u64::from(y)).sum();
        self.luma.push(sum as f32 / luma.len().max(1) as f32);
        Ok(())
    }
}
