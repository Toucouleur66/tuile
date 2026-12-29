// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A part's frames encoded by the browser's WebCodecs, into the MP4 a
//! farm's part is: one video track, a constant frame rate, written by
//! `tuile-mp4`. It runs in a page or in a worker.
//!
//! The bindings to `VideoEncoder`, `VideoFrame` and `EncodedVideoChunk` are
//! written here with `wasm-bindgen`: `web-sys` has them only behind its
//! unstable APIs, a flag the whole build would have to carry.

use std::cell::RefCell;
use std::rc::Rc;

use futures_channel::oneshot;
use js_sys::{Object, Promise, Reflect, Uint8Array};
use tuile_mp4::{Codec, Muxer, ParameterSets};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = VideoEncoder)]
    type JsEncoder;
    #[wasm_bindgen(constructor, catch, js_class = "VideoEncoder")]
    fn new(init: &Object) -> Result<JsEncoder, JsValue>;
    #[wasm_bindgen(static_method_of = JsEncoder, js_class = "VideoEncoder", js_name = isConfigSupported)]
    fn is_config_supported(config: &Object) -> Promise;
    #[wasm_bindgen(method, catch)]
    fn configure(this: &JsEncoder, config: &Object) -> Result<(), JsValue>;
    #[wasm_bindgen(method, catch)]
    fn encode(this: &JsEncoder, frame: &JsFrame, options: &Object) -> Result<(), JsValue>;
    #[wasm_bindgen(method)]
    fn flush(this: &JsEncoder) -> Promise;
    #[wasm_bindgen(method, catch)]
    fn close(this: &JsEncoder) -> Result<(), JsValue>;
    #[wasm_bindgen(method, getter, js_name = encodeQueueSize)]
    fn encode_queue_size(this: &JsEncoder) -> u32;
    #[wasm_bindgen(method, setter, js_name = ondequeue)]
    fn set_ondequeue(this: &JsEncoder, handler: &JsValue);

    #[wasm_bindgen(js_name = VideoFrame)]
    type JsFrame;
    #[wasm_bindgen(constructor, catch, js_class = "VideoFrame")]
    fn new(data: &Uint8Array, init: &Object) -> Result<JsFrame, JsValue>;
    #[wasm_bindgen(method, js_name = close)]
    fn close_frame(this: &JsFrame);

    #[wasm_bindgen(js_name = EncodedVideoChunk)]
    type JsChunk;
    #[wasm_bindgen(method, getter, js_name = byteLength)]
    fn byte_length(this: &JsChunk) -> u32;
    #[wasm_bindgen(method, getter, js_name = type)]
    fn kind(this: &JsChunk) -> String;
    #[wasm_bindgen(method, catch, js_name = copyTo)]
    fn copy_to(this: &JsChunk, into: &Uint8Array) -> Result<(), JsValue>;
}

/// What a part is encoded with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Video {
    Av1,
    H264,
}

/// How a part is encoded.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub video: Video,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bits_per_second: f64,
    /// A key frame every so many frames; a part's first frame is one.
    pub key_every: u32,
}

impl Settings {
    /// The codec string WebCodecs is asked for: a level the size and rate
    /// fit in.
    pub fn codec(&self) -> String {
        let samples = u64::from(self.width) * u64::from(self.height) * u64::from(self.fps);
        let big = samples > 1920 * 1080 * 30;
        match (self.video, big) {
            (Video::Av1, false) => "av01.0.08M.08".into(),
            (Video::Av1, true) => "av01.0.13M.08".into(),
            (Video::H264, false) => "avc1.640028".into(),
            (Video::H264, true) => "avc1.640033".into(),
        }
    }

    fn config(&self) -> Result<Object, String> {
        let config = Object::new();
        set(&config, "codec", &self.codec().into())?;
        set(&config, "width", &self.width.into())?;
        set(&config, "height", &self.height.into())?;
        set(&config, "framerate", &self.fps.into())?;
        set(&config, "bitrate", &self.bits_per_second.into())?;
        set(&config, "latencyMode", &"quality".into())?;
        if self.video == Video::H264 {
            let avc = Object::new();
            // Length-prefixed units, the record in the metadata: an mp4's.
            set(&avc, "format", &"avc".into())?;
            set(&config, "avc", &avc)?;
        }
        Ok(config)
    }
}

fn set(on: &Object, key: &str, value: &JsValue) -> Result<(), String> {
    Reflect::set(on, &key.into(), value)
        .map(|_| ())
        .map_err(|e| said(&e))
}

fn said(error: &JsValue) -> String {
    if let Some(error) = error.dyn_ref::<web_sys::DomException>() {
        return format!("{}: {}", error.name(), error.message());
    }
    error
        .dyn_ref::<js_sys::Error>()
        .map(|e| String::from(e.message()))
        .or_else(|| error.as_string())
        .unwrap_or_else(|| format!("{error:?}"))
}

/// One encoded frame, in the order it came out.
struct Chunk {
    bytes: Vec<u8>,
    key: bool,
}

/// What the encoder's callbacks hand over.
#[derive(Default)]
struct Out {
    chunks: Vec<Chunk>,
    /// The stream's record, when the encoder gives it.
    record: Option<Vec<u8>>,
    failed: Option<String>,
    dequeued: Option<oneshot::Sender<()>>,
}

/// A part being encoded: frames in, an MP4 out.
pub struct Encoder {
    settings: Settings,
    encoder: JsEncoder,
    out: Rc<RefCell<Out>>,
    frames: u64,
    _output: Closure<dyn FnMut(JsValue, JsValue)>,
    _error: Closure<dyn FnMut(JsValue)>,
    _dequeue: Closure<dyn FnMut()>,
}

/// Frames waiting in the encoder before the next is held back.
const QUEUE: u32 = 8;

impl Encoder {
    /// An encoder for `settings`, refused when the browser cannot encode
    /// them.
    pub async fn new(settings: Settings) -> Result<Self, String> {
        let config = settings.config()?;
        let support = JsFuture::from(JsEncoder::is_config_supported(&config))
            .await
            .map_err(|e| said(&e))?;
        let supported = Reflect::get(&support, &"supported".into()).map_err(|e| said(&e))?;
        if !supported.is_truthy() {
            return Err(format!("this browser cannot encode {}", settings.codec()));
        }
        Self::open(settings)
    }

    /// An encoder for `settings`, opened at once, without asking first
    /// whether the browser can encode them: what a render's sink opens when
    /// it is told the picture's size, which it cannot wait in. Settings the
    /// browser refuses fail the next frame pushed, or the finish.
    pub fn open(settings: Settings) -> Result<Self, String> {
        let config = settings.config()?;
        let out = Rc::new(RefCell::new(Out::default()));
        let output = {
            let out = out.clone();
            Closure::<dyn FnMut(JsValue, JsValue)>::new(move |chunk: JsValue, meta: JsValue| {
                let chunk: JsChunk = chunk.unchecked_into();
                let bytes = Uint8Array::new_with_length(chunk.byte_length());
                let mut out = out.borrow_mut();
                if let Err(e) = chunk.copy_to(&bytes) {
                    out.failed.get_or_insert(said(&e));
                    return;
                }
                if out.record.is_none() {
                    out.record = record_of(&meta);
                }
                out.chunks.push(Chunk {
                    bytes: bytes.to_vec(),
                    key: chunk.kind() == "key",
                });
            })
        };
        let error = {
            let out = out.clone();
            Closure::<dyn FnMut(JsValue)>::new(move |e: JsValue| {
                out.borrow_mut().failed.get_or_insert(said(&e));
            })
        };
        let dequeue = {
            let out = out.clone();
            Closure::<dyn FnMut()>::new(move || {
                if let Some(waiting) = out.borrow_mut().dequeued.take() {
                    let _ = waiting.send(());
                }
            })
        };
        let init = Object::new();
        set(&init, "output", output.as_ref())?;
        set(&init, "error", error.as_ref())?;
        let encoder = JsEncoder::new(&init).map_err(|e| said(&e))?;
        encoder.configure(&config).map_err(|e| said(&e))?;
        encoder.set_ondequeue(dequeue.as_ref());
        Ok(Self {
            settings,
            encoder,
            out,
            frames: 0,
            _output: output,
            _error: error,
            _dequeue: dequeue,
        })
    }

    fn failed(&self) -> Result<(), String> {
        match &self.out.borrow().failed {
            Some(why) => Err(why.clone()),
            None => Ok(()),
        }
    }

    /// Frames pushed so far.
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Encodes the next frame, as planar 4:2:0 (`I420`): the luma plane
    /// then the two chroma planes, each of half the size. Waits while the
    /// encoder holds enough frames already.
    pub async fn push_i420(&mut self, i420: &[u8]) -> Result<(), String> {
        self.fits(i420)?;
        self.failed()?;
        while self.encoder.encode_queue_size() >= QUEUE {
            let (sender, receiver) = oneshot::channel();
            self.out.borrow_mut().dequeued = Some(sender);
            let _ = receiver.await;
            self.failed()?;
        }
        self.enqueue_i420(i420)
    }

    /// Hands the next frame to the encoder without waiting, however many it
    /// holds: for a caller that cannot wait, and paces itself — a render,
    /// which waits for each picture to come back from the GPU before it
    /// hands it over, giving the encoder its turn.
    pub fn enqueue_i420(&mut self, i420: &[u8]) -> Result<(), String> {
        self.fits(i420)?;
        self.failed()?;
        let fps = f64::from(self.settings.fps.max(1));
        let init = Object::new();
        set(&init, "format", &"I420".into())?;
        set(&init, "codedWidth", &self.settings.width.into())?;
        set(&init, "codedHeight", &self.settings.height.into())?;
        set(
            &init,
            "timestamp",
            &(self.frames as f64 * 1e6 / fps).round().into(),
        )?;
        set(&init, "duration", &(1e6 / fps).round().into())?;
        let frame = JsFrame::new(&Uint8Array::from(i420), &init).map_err(|e| said(&e))?;
        let options = Object::new();
        let key = self.frames % u64::from(self.settings.key_every.max(1)) == 0;
        set(&options, "keyFrame", &key.into())?;
        let encoded = self.encoder.encode(&frame, &options);
        frame.close_frame();
        encoded.map_err(|e| said(&e))?;
        self.frames += 1;
        Ok(())
    }

    /// Whether `i420` is a frame of the settings' size.
    fn fits(&self, i420: &[u8]) -> Result<(), String> {
        let (w, h) = (self.settings.width as usize, self.settings.height as usize);
        let expected = w * h + 2 * w.div_ceil(2) * h.div_ceil(2);
        if i420.len() != expected {
            return Err(format!("{} bytes, not a {w}×{h} I420 frame", i420.len()));
        }
        Ok(())
    }

    /// Every frame encoded, the part as an MP4.
    pub async fn finish(self) -> Result<Vec<u8>, String> {
        let flushed = JsFuture::from(self.encoder.flush()).await;
        let _ = self.encoder.close();
        self.failed()?;
        flushed.map_err(|e| said(&e))?;
        let out = std::mem::take(&mut *self.out.borrow_mut());
        if out.chunks.len() as u64 != self.frames {
            return Err(format!(
                "{} frames encoded of {}",
                out.chunks.len(),
                self.frames
            ));
        }
        let first = out
            .chunks
            .first()
            .ok_or_else(|| "no frame to encode".to_string())?;
        let codec = match self.settings.video {
            // An `av1C` record when the encoder says one; derived from the
            // stream's sequence header otherwise.
            Video::Av1 => match out.record {
                Some(record) if record.first() == Some(&0x81) => Codec::Av1(record),
                _ => Codec::Av1(tuile_mp4::av1_config(&first.bytes).map_err(|e| e.to_string())?),
            },
            Video::H264 => {
                let record = out
                    .record
                    .ok_or_else(|| "the encoder gave no avcC record".to_string())?;
                Codec::Avc(ParameterSets::from_avcc(&record).map_err(|e| e.to_string())?)
            }
        };
        let size = |v: u32| u16::try_from(v).map_err(|_| format!("{v} pixels: too large"));
        let mut muxer = Muxer::with(
            size(self.settings.width)?,
            size(self.settings.height)?,
            self.settings.fps,
            codec,
        )
        .map_err(|e| e.to_string())?;
        for (index, chunk) in out.chunks.into_iter().enumerate() {
            muxer
                .push(index as u64, chunk.bytes, chunk.key)
                .map_err(|e| e.to_string())?;
        }
        muxer.finish().map_err(|e| e.to_string())
    }
}

/// `metadata.decoderConfig.description`, when the encoder says it.
fn record_of(meta: &JsValue) -> Option<Vec<u8>> {
    let config = Reflect::get(meta, &"decoderConfig".into()).ok()?;
    if config.is_undefined() || config.is_null() {
        return None;
    }
    let description = Reflect::get(&config, &"description".into()).ok()?;
    if description.is_undefined() || description.is_null() {
        return None;
    }
    if let Some(view) = description.dyn_ref::<js_sys::DataView>() {
        let bytes = Uint8Array::new_with_byte_offset_and_length(
            &view.buffer(),
            view.byte_offset() as u32,
            view.byte_length() as u32,
        );
        return Some(bytes.to_vec());
    }
    Some(Uint8Array::new(&description).to_vec())
}

/// A picture `width` pixels wide of the I420 frame `i420`, `coded` its size:
/// an `ImageBitmap` the browser scales, to be transferred to the page and
/// drawn there. In a page or in a worker.
pub async fn preview_of_i420(
    i420: &[u8],
    coded: [u32; 2],
    width: u32,
) -> Result<web_sys::ImageBitmap, String> {
    let init = Object::new();
    set(&init, "format", &"I420".into())?;
    set(&init, "codedWidth", &coded[0].into())?;
    set(&init, "codedHeight", &coded[1].into())?;
    set(&init, "timestamp", &0.into())?;
    let frame = JsFrame::new(&Uint8Array::from(i420), &init).map_err(|e| said(&e))?;
    let width = width.clamp(1, coded[0].max(1));
    let height =
        (u64::from(coded[1]) * u64::from(width) / u64::from(coded[0].max(1))).max(1) as u32;
    let options = Object::new();
    set(&options, "resizeWidth", &width.into())?;
    set(&options, "resizeHeight", &height.into())?;
    set(&options, "resizeQuality", &"medium".into())?;
    let made = (|| {
        let global = js_sys::global();
        let create: js_sys::Function = js_sys::Reflect::get(&global, &"createImageBitmap".into())
            .map_err(|e| said(&e))?
            .dyn_into()
            .map_err(|_| "no createImageBitmap here".to_string())?;
        create
            .call2(&global, &frame, &options)
            .map_err(|e| said(&e))?
            .dyn_into::<Promise>()
            .map_err(|_| "createImageBitmap gave no promise".to_string())
    })();
    let bitmap = match made {
        Ok(promise) => JsFuture::from(promise).await.map_err(|e| said(&e)),
        Err(why) => Err(why),
    };
    frame.close_frame();
    bitmap?
        .dyn_into::<web_sys::ImageBitmap>()
        .map_err(|_| "createImageBitmap gave no picture".to_string())
}
