// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Encoding and writing a frame, on a thread of their own.
//!
//! The engine hands a finished frame over and goes on to draw the next while
//! this thread encodes and writes the last. The hand-off is one slot, latest
//! frame wins: a frame still in it when a newer one arrives is replaced, so
//! the queue never grows and the terminal is never shown a frame that is
//! older than one already finished. The engine never waits for the terminal.
//!
//! The thread is the only writer of frames while it runs; the session writes
//! its own lines (the start, the end) before it is spawned and after it is
//! joined. Each frame is one synchronized update, and the encoder's
//! new-before-old image swap is unchanged: one encoder, one thread.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::chrome::{self, Placed};
use crate::encode::{Encoder, Frame, Span};
use crate::stats::EngineSplit;

/// Synchronized output: the terminal shows nothing of a frame until all of
/// it has arrived. A terminal without it ignores both.
const BEGIN_FRAME: &[u8] = b"\x1b[?2026h";
const END_FRAME: &[u8] = b"\x1b[?2026l";

/// A panel's content, owned: it goes to the writer thread.
#[derive(Debug, Clone, PartialEq)]
pub struct Picked {
    /// What the first row says.
    pub title: String,
    /// Each line's name and what is said of it.
    pub items: Vec<(String, String)>,
    /// The lines marked: the layer drawn, the tilesets on.
    pub marked: Vec<usize>,
    pub cursor: usize,
    /// Whether the lines are choices, else text (see `chrome::Picker`).
    pub numbered: bool,
}

/// What the terminal is to show next: a finished frame, a redraw of the screen
/// as it now is (the help page, the stats, a resize), or both.
pub struct Job {
    /// A new frame: opaque RGBA8, tightly packed, of `size`.
    pub rgba: Option<Vec<u8>>,
    pub size: (u32, u32),
    pub placed: Placed,
    pub credits: String,
    /// The layers panel, when it is open.
    pub picker: Option<Picked>,
    /// The status line's text, and the panel under it.
    pub status: String,
    pub report: String,
    /// The help page is up: a frame is then only kept.
    pub help: bool,
    /// The page was up until this job.
    pub help_was_up: bool,
    /// Draw the screen even with no new frame.
    pub redraw: bool,
    /// Draw the panel's rows alone, with nothing of the picture.
    pub panel_only: bool,
    /// Save the last frame, as it was sent, as a PNG at this path.
    pub capture: Option<PathBuf>,
    /// Put this on the clipboard, by the terminal's own sequence.
    pub copy: Option<String>,
    /// How long the engine took to bring this frame up, from the last hand-over.
    pub engine: Duration,
    pub split: EngineSplit,
    /// When the engine handed it over.
    pub handed: Instant,
}

/// A frame written: what it cost, and its buffer back.
pub struct Done {
    pub engine: Duration,
    pub split: EngineSplit,
    /// Time in the slot before the thread took it.
    pub queued: Duration,
    pub encode: Duration,
    pub compress: Duration,
    pub base64: Duration,
    pub write: Duration,
    pub bytes: usize,
    pub size: (u32, u32),
    /// When the write ended.
    pub ended: Instant,
    pub buffer: Vec<u8>,
}

#[derive(Default)]
struct State {
    job: Option<Job>,
    closed: bool,
}

/// One slot, latest wins.
#[derive(Default)]
pub struct Slot {
    state: Mutex<State>,
    wake: Condvar,
}

impl Slot {
    /// Puts `job` in the slot, never waiting. What it replaces is not lost:
    /// a frame the replaced job held, when `job` brings none, goes with
    /// `job`, and a redraw it asked for is still asked for. Returns the
    /// buffer of a frame that was replaced by a newer one and so will never
    /// be shown.
    pub fn put(&self, mut job: Job) -> Option<Vec<u8>> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut dropped = None;
        if let Some(mut old) = state.job.take() {
            job.redraw |= old.redraw;
            // Rows alone only when nothing else is waiting to be drawn.
            job.panel_only &= old.panel_only;
            job.capture = job.capture.take().or(old.capture.take());
            job.copy = job.copy.take().or(old.copy.take());
            job.help_was_up |= old.help_was_up;
            if job.rgba.is_none() && old.rgba.is_some() {
                job.rgba = old.rgba.take();
                job.size = old.size;
                job.engine = old.engine;
                job.split = old.split;
                job.handed = old.handed;
            } else {
                dropped = old.rgba.take();
            }
        }
        state.job = Some(job);
        self.wake.notify_one();
        dropped
    }

    /// The frame in the slot, waiting for one; `None` once the slot is closed
    /// and empty.
    pub fn take(&self) -> Option<Job> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(job) = state.job.take() {
                return Some(job);
            }
            if state.closed {
                return None;
            }
            state = self.wake.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// Whether a frame is in the slot, not yet taken to be written.
    pub fn waiting(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.job.as_ref().is_some_and(|job| job.rgba.is_some())
    }

    /// No frame will follow: the thread finishes what it holds and ends.
    pub fn close(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.closed = true;
        self.wake.notify_one();
    }
}

/// The thread, and the way to it and back.
pub struct Writer {
    slot: Arc<Slot>,
    results: Receiver<Result<Option<Done>, String>>,
    captures: Receiver<Result<PathBuf, String>>,
    thread: Option<JoinHandle<()>>,
}

impl Writer {
    /// Starts the thread over `encoder` and `out`; `dump` writes each frame
    /// also as a PNG.
    pub fn spawn(
        encoder: Encoder,
        out: impl Write + Send + 'static,
        dump: Option<PathBuf>,
    ) -> std::io::Result<Self> {
        let slot = Arc::new(Slot::default());
        let (tx, results) = channel();
        let (captured, captures) = channel();
        let thread = {
            let slot = Arc::clone(&slot);
            std::thread::Builder::new()
                .name("tuile-terminal-writer".to_owned())
                .spawn(move || run(&slot, encoder, out, dump, &tx, captured))?
        };
        Ok(Self {
            slot,
            results,
            captures,
            thread: Some(thread),
        })
    }

    /// Hands a job over; the buffer of a frame it replaced unshown, if any.
    pub fn hand_over(&self, job: Job) -> Option<Vec<u8>> {
        self.slot.put(job)
    }

    /// Whether a frame handed over waits while another is written.
    pub fn waiting(&self) -> bool {
        self.slot.waiting()
    }

    /// The frames written since the last call, or why the thread failed.
    pub fn written(&self) -> Result<Vec<Done>, String> {
        let mut done = Vec::new();
        while let Ok(result) = self.results.try_recv() {
            done.extend(result?);
        }
        Ok(done)
    }

    /// The captures saved (the path) or failed (why) since the last call.
    pub fn captured(&self) -> Vec<Result<PathBuf, String>> {
        self.captures.try_iter().collect()
    }

    /// Ends the thread after the frame it holds, and collects the rest.
    pub fn finish(&mut self) -> Result<Vec<Done>, String> {
        self.slot.close();
        if let Some(thread) = self.thread.take() {
            thread
                .join()
                .map_err(|_| "the writer thread panicked".to_owned())?;
        }
        self.written()
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.slot.close();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(
    slot: &Slot,
    encoder: Encoder,
    out: impl Write,
    dump: Option<PathBuf>,
    results: &Sender<Result<Option<Done>, String>>,
    captured: Sender<Result<PathBuf, String>>,
) {
    let mut writer = Written {
        encoder,
        out,
        bytes: Vec::new(),
        last: Vec::new(),
        last_size: (0, 0),
        dump,
        n: 0,
        captured,
    };
    while let Some(job) = slot.take() {
        let result = writer.write(job);
        let failed = result.is_err();
        if results.send(result).is_err() || failed {
            return;
        }
    }
}

/// What the thread keeps between jobs: the encoder, the terminal, the bytes
/// of a frame, and the last frame (what a redraw shows again).
struct Written<W: Write> {
    encoder: Encoder,
    out: W,
    bytes: Vec<u8>,
    last: Vec<u8>,
    last_size: (u32, u32),
    dump: Option<PathBuf>,
    n: u64,
    /// Where the outcome of each capture goes.
    captured: Sender<Result<PathBuf, String>>,
}

impl<W: Write> Written<W> {
    /// The last frame, as it was sent, as a PNG at `path`: the engine's
    /// pixels at their own size, not the terminal's picture.
    fn capture(&self, path: &Path) -> Result<PathBuf, String> {
        if self.last_size == (0, 0) {
            return Err("no frame has been drawn yet".to_owned());
        }
        let frame = Frame {
            rgba: &self.last,
            size: self.last_size,
        };
        let png = crate::encode::png_of(frame).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::write(path, png).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(path.to_path_buf())
    }

    /// Puts `job` on the terminal. A frame is reported; a redraw alone is not.
    fn write(&mut self, job: Job) -> Result<Option<Done>, String> {
        let began = Instant::now();
        let new_frame = job.rgba.is_some();
        let mut returned = Vec::new();
        if let Some(pixels) = job.rgba {
            returned = std::mem::replace(&mut self.last, pixels);
            self.last_size = job.size;
        }
        if let Some(path) = &job.capture {
            let _ = self.captured.send(self.capture(path));
        }
        if let Some(text) = &job.copy {
            self.out
                .write_all(&crate::clipboard::sequence(text))
                .and_then(|()| self.out.flush())
                .map_err(|e| format!("writing the clipboard: {e}"))?;
        }
        // Under the help page a frame is only kept, to be drawn when it goes.
        if (job.help && !job.redraw) || (!new_frame && !job.redraw) {
            return Ok(None);
        }
        let placed = &job.placed;
        self.bytes.clear();
        self.bytes.extend_from_slice(BEGIN_FRAME);
        let mut encoded_size = self.last_size;
        // The panel's rows alone: nothing of the picture, the credits or
        // the help is written.
        let panel_only = job.panel_only && !job.help && !new_frame;
        if panel_only {
        } else if job.help {
            chrome::draw_help(&mut self.bytes, placed, self.encoder.output(), &job.credits);
        } else if self.last_size != (0, 0) {
            // A new frame goes as it is; a redraw shows the last one at the
            // size the picture now is, rescaled until the engine's arrives
            // (a picture is never replaced by a blank).
            let rescaled = (!new_frame && self.last_size != placed.layout.frame)
                .then(|| chrome::rescaled(&self.last, self.last_size, placed.layout.frame));
            encoded_size = if rescaled.is_some() {
                placed.layout.frame
            } else {
                self.last_size
            };
            let frame = Frame {
                rgba: rescaled.as_deref().unwrap_or(&self.last),
                size: encoded_size,
            };
            let span = Span {
                cols: placed.layout.cols,
                rows: placed.layout.rows,
            };
            self.encoder
                .encode(frame, span, &mut self.bytes)
                .map_err(|e| e.to_string())?;
        } else if job.help_was_up {
            chrome::blank_picture(&mut self.bytes, placed);
        }
        if !panel_only {
            chrome::draw_credits(&mut self.bytes, placed, &job.credits);
        }
        if let Some(picked) = &job.picker {
            chrome::draw_picker(
                &mut self.bytes,
                placed,
                &chrome::Picker {
                    title: &picked.title,
                    items: &picked.items,
                    marked: &picked.marked,
                    cursor: picked.cursor,
                    numbered: picked.numbered,
                },
            );
        }
        if !panel_only {
            chrome::draw_status(&mut self.bytes, placed, &job.status, &job.report);
        }
        self.bytes.extend_from_slice(END_FRAME);
        let encoded = Instant::now();
        self.out
            .write_all(&self.bytes)
            .and_then(|()| self.out.flush())
            .map_err(|e| format!("writing a frame: {e}"))?;
        let ended = Instant::now();
        if !new_frame {
            return Ok(None);
        }
        self.n += 1;
        let stages = self.encoder.stages();
        tracing::info!(
            target: "tuile_terminal::frame",
            n = self.n,
            output = self.encoder.output().name(),
            width = encoded_size.0,
            height = encoded_size.1,
            bytes = self.bytes.len(),
            engine_ms = job.engine.as_secs_f64() * 1e3,
            queued_ms = began.saturating_duration_since(job.handed).as_secs_f64() * 1e3,
            encode_ms = (encoded - began).as_secs_f64() * 1e3,
            zlib_ms = stages.compress.as_secs_f64() * 1e3,
            base64_ms = stages.base64.as_secs_f64() * 1e3,
            write_ms = (ended - encoded).as_secs_f64() * 1e3,
            "frame sent"
        );
        if let Some(dir) = &self.dump {
            let frame = Frame {
                rgba: &self.last,
                size: self.last_size,
            };
            dump_frame(dir, self.n, frame).map_err(|e| format!("dumping a frame: {e}"))?;
        }
        Ok(Some(Done {
            engine: job.engine,
            split: job.split,
            queued: began.saturating_duration_since(job.handed),
            encode: encoded - began,
            compress: stages.compress,
            base64: stages.base64,
            write: ended - encoded,
            bytes: self.bytes.len(),
            size: encoded_size,
            ended,
            buffer: returned,
        }))
    }
}

fn dump_frame(dir: &std::path::Path, n: u64, frame: Frame<'_>) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    let png = crate::encode::png_of(frame)?;
    std::fs::write(dir.join(format!("engine-{n:05}.png")), png)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chrome::StatsMode;
    use crate::output::{Output, TerminalSize};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn placed() -> Placed {
        Placed::new(
            Output::ApcGraphics,
            TerminalSize {
                cols: 12,
                rows: 8,
                pixels: None,
            },
            None,
            StatsMode::Compact,
        )
    }

    /// A new frame of 4x4 pixels, all `tag`.
    fn frame(tag: u8, handed: Instant) -> Job {
        Job {
            rgba: Some(vec![tag; 4 * 4 * 4]),
            size: (4, 4),
            placed: placed(),
            credits: String::new(),
            picker: None,
            status: format!("frame {tag}"),
            report: String::new(),
            help: false,
            help_was_up: false,
            redraw: false,
            panel_only: false,
            capture: None,
            copy: None,
            engine: Duration::from_millis(5),
            split: EngineSplit::default(),
            handed,
        }
    }

    /// The screen drawn again, with no new frame.
    fn redraw(handed: Instant) -> Job {
        Job {
            rgba: None,
            redraw: true,
            status: "redrawn".to_owned(),
            ..frame(0, handed)
        }
    }

    /// A frame not taken is replaced by the next: the queue is one slot, and
    /// what comes out is the latest.
    #[test]
    fn the_slot_keeps_the_latest_frame_only() {
        let slot = Slot::default();
        let now = Instant::now();
        assert!(slot.put(frame(1, now)).is_none());
        let dropped = slot.put(frame(2, now)).expect("the first is dropped");
        assert_eq!(dropped[0], 1);
        assert_eq!(slot.take().expect("a job").rgba.expect("a frame")[0], 2);
        slot.close();
        assert!(slot.take().is_none(), "closed and empty");
    }

    /// A redraw that replaces a frame no one took does not lose it: the
    /// frame goes with the redraw.
    #[test]
    fn a_redraw_takes_the_frame_it_replaces_with_it() {
        let slot = Slot::default();
        let now = Instant::now();
        slot.put(frame(1, now));
        assert!(slot.put(redraw(now)).is_none(), "nothing is dropped");
        let job = slot.take().expect("a job");
        assert_eq!(job.rgba.expect("the frame is kept")[0], 1);
        assert!(job.redraw);
        // And a frame that replaces a redraw still draws the screen.
        slot.put(redraw(now));
        slot.put(frame(2, now));
        assert!(slot.take().expect("a job").redraw);
    }

    /// A taker blocked in an empty slot wakes for a job, and for the end.
    #[test]
    fn a_waiting_taker_wakes_for_a_job_and_for_the_close() {
        let slot = Arc::new(Slot::default());
        let seen = Arc::new(AtomicUsize::new(0));
        let taker = {
            let (slot, seen) = (Arc::clone(&slot), Arc::clone(&seen));
            std::thread::spawn(move || {
                while slot.take().is_some() {
                    seen.fetch_add(1, Ordering::SeqCst);
                }
            })
        };
        slot.put(frame(1, Instant::now()));
        while seen.load(Ordering::SeqCst) == 0 {
            std::thread::sleep(Duration::from_millis(2));
        }
        slot.close();
        taker.join().expect("the taker ends");
        assert_eq!(seen.load(Ordering::SeqCst), 1);
    }

    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);

    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("bytes").extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Sink {
        fn text(&self) -> String {
            String::from_utf8_lossy(&self.0.lock().expect("bytes")).into_owned()
        }
    }

    /// Hands `jobs` over one at a time, each written before the next, and
    /// ends the thread: the frames reported.
    fn run_jobs(sink: &Sink, jobs: Vec<Job>) -> Vec<Done> {
        let mut writer =
            Writer::spawn(Encoder::new(Output::ApcGraphics), sink.clone(), None).expect("thread");
        let mut done = Vec::new();
        for job in jobs {
            let before = sink.0.lock().expect("bytes").len();
            let help_only = job.help && !job.redraw;
            writer.hand_over(job);
            let began = Instant::now();
            while !help_only
                && sink.0.lock().expect("bytes").len() == before
                && began.elapsed() < Duration::from_secs(30)
            {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        done.extend(writer.finish().expect("clean end"));
        done
    }

    /// A frame handed over is written as one synchronized update with the
    /// status line, and reported with its buffer.
    #[test]
    fn a_frame_is_written_as_a_synchronized_update() {
        let sink = Sink::default();
        let done = run_jobs(&sink, vec![frame(7, Instant::now())]);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].size, (4, 4));
        let text = sink.text();
        assert!(text.starts_with("\x1b[?2026h"), "{text:?}");
        assert!(text.contains("frame 7"), "{text:?}");
        assert!(text.ends_with("\x1b[?2026l"), "{text:?}");
    }

    /// A redraw alone shows the last frame again, and is not a frame sent.
    #[test]
    fn a_redraw_shows_the_last_frame_again() {
        let sink = Sink::default();
        let now = Instant::now();
        let done = run_jobs(&sink, vec![frame(3, now), redraw(now)]);
        assert_eq!(done.len(), 1, "the redraw is not counted");
        let text = sink.text();
        assert_eq!(text.matches("a=T").count(), 2, "{text:?}");
        assert!(text.contains("redrawn"), "{text:?}");
    }

    /// The layers panel an open session shows is drawn by the writer thread,
    /// from the content the job carries.
    #[test]
    fn the_layers_panel_is_drawn_from_the_job() {
        let sink = Sink::default();
        let mut job = frame(4, Instant::now());
        job.placed = Placed::with_panel(
            Output::ApcGraphics,
            TerminalSize {
                cols: 40,
                rows: 20,
                pixels: None,
            },
            None,
            StatsMode::Compact,
            "",
            chrome::picker_rows(2),
        );
        job.picker = Some(Picked {
            title: chrome::LAYERS_TITLE.to_owned(),
            items: vec![
                ("Aerial layer".to_owned(), "someone".to_owned()),
                ("Streets layer".to_owned(), "someone else".to_owned()),
            ],
            marked: vec![0],
            cursor: 1,
            numbered: true,
        });
        run_jobs(&sink, vec![job]);
        let text = sink.text();
        assert!(
            text.contains("Aerial layer") && text.contains("Streets layer"),
            "{text:?}"
        );
    }

    /// A panel's rows alone are written with nothing of the picture, the
    /// credits or the status in them, and never lose a frame waiting.
    #[test]
    fn the_panel_rows_alone_carry_no_picture() {
        let sink = Sink::default();
        let now = Instant::now();
        let mut rows = redraw(now);
        rows.panel_only = true;
        rows.placed = Placed::with_panel(
            Output::ApcGraphics,
            TerminalSize {
                cols: 40,
                rows: 20,
                pixels: None,
            },
            None,
            StatsMode::Compact,
            "",
            chrome::picker_rows(1),
        );
        rows.picker = Some(Picked {
            title: "budget".to_owned(),
            items: vec![("pressure normal".to_owned(), String::new())],
            marked: Vec::new(),
            cursor: 0,
            numbered: false,
        });
        run_jobs(&sink, vec![frame(3, now), rows]);
        let text = sink.text();
        assert_eq!(
            text.matches("a=T").count(),
            1,
            "only the frame's picture: {text:?}"
        );
        assert!(text.contains("pressure normal"), "{text:?}");
        assert_eq!(text.matches("redrawn").count(), 0, "no status: {text:?}");
    }

    /// A capture saves the last frame as it was sent — the engine's
    /// pixels at their own size — as a PNG, and says where; asked before any
    /// frame, it says there is none and the thread lives on.
    #[test]
    fn a_capture_saves_the_frame_at_its_full_size() {
        let dir = tempfile::tempdir().expect("a directory");
        let path = dir.path().join("sub").join("shot.png");
        let sink = Sink::default();
        let mut writer =
            Writer::spawn(Encoder::new(Output::ApcGraphics), sink.clone(), None).expect("thread");
        let mut early = redraw(Instant::now());
        early.capture = Some(path.clone());
        writer.hand_over(early);
        let wait = |writer: &Writer| loop {
            let outcomes = writer.captured();
            if let Some(outcome) = outcomes.into_iter().next() {
                break outcome;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(wait(&writer).is_err(), "no frame yet");
        let mut job = frame(2, Instant::now());
        job.capture = Some(path.clone());
        writer.hand_over(job);
        assert_eq!(wait(&writer), Ok(path.clone()));
        let _ = writer.finish();
        let decoder = png::Decoder::new(std::io::BufReader::new(
            std::fs::File::open(&path).expect("the file"),
        ));
        let reader = decoder.read_info().expect("a png");
        assert_eq!((reader.info().width, reader.info().height), (4, 4));
    }

    /// A link to copy is written whole, by itself, and not lost to a newer
    /// job that takes its place in the slot.
    #[test]
    fn a_link_to_copy_reaches_the_terminal() {
        let slot = Slot::default();
        let mut copy = redraw(Instant::now());
        copy.copy = Some("tuile".to_owned());
        slot.put(copy);
        slot.put(frame(1, Instant::now()));
        let job = slot.take().expect("a job");
        assert_eq!(job.copy.as_deref(), Some("tuile"));
        let sink = Sink::default();
        run_jobs(&sink, vec![job]);
        let text = sink.text();
        assert_eq!(
            text.matches("\x1b]52;c;dHVpbGU=\x1b\\").count(),
            1,
            "{text:?}"
        );
    }

    /// Under the help page a frame is kept and nothing is drawn.
    #[test]
    fn under_the_help_page_a_frame_is_only_kept() {
        let sink = Sink::default();
        let mut under = frame(5, Instant::now());
        under.help = true;
        let done = run_jobs(&sink, vec![under]);
        assert!(done.is_empty());
        assert_eq!(sink.text(), "");
    }

    /// A terminal that cannot be written to is an error the session sees.
    #[test]
    fn a_failed_write_is_reported() {
        struct Broken;
        impl Write for Broken {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut writer =
            Writer::spawn(Encoder::new(Output::ApcGraphics), Broken, None).expect("thread");
        writer.hand_over(frame(1, Instant::now()));
        let why = loop {
            match writer.written() {
                Err(why) => break why,
                Ok(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        };
        assert!(why.contains("writing a frame"), "{why}");
        let _ = writer.finish();
    }
}
