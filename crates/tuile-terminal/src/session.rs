// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A session in the terminal: the terminal taken over and asked what it
//! shows, the viewer brought up off screen at the frame that fits, and then
//! the loop — the person's gestures to the viewer, the viewer's finished
//! frames to the terminal — until the person quits.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::Context as _;
use tuile_viewer::offscreen::{self, Asked, OffscreenStart, OffscreenViewer};
use tuile_viewer::ViewerHost;

use crate::chrome::{self, Placed, StatsMode};
use crate::encode::{Encoder, Frame, Span};
use crate::input::{gesture_in, Gesture, PanelAction};
use crate::options::{usage, Options};
use crate::output::{Output, TerminalSize};
use crate::pace::Pace;
use crate::screen::{Guard, ProcessModes};
use crate::stats::{EngineSplit, FrameTimes, Stats};

/// Synchronized output: the terminal shows nothing of a frame until all of
/// it has arrived. A terminal without it ignores both.
const BEGIN_FRAME: &[u8] = b"\x1b[?2026h";
const END_FRAME: &[u8] = b"\x1b[?2026l";

/// Exit codes, as the window's viewer has them.
const EXIT_FAILED: i32 = 1;
const EXIT_USAGE: i32 = 2;

/// Runs the globe in this terminal for `host`, from the command line to the
/// terminal given back, and ends the process.
pub fn main(host: impl ViewerHost + 'static) -> ! {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let host: Arc<dyn ViewerHost> = Arc::new(host);
    let (options, rest) = match crate::options::split(&args) {
        Ok(split) => split,
        Err(why) => usage_error(&why),
    };
    if options.help {
        // The help never waits on a configuration file, which may be the
        // very thing that is wrong.
        let flags = ["--help".to_owned()];
        match offscreen::from_command_line(host, &flags, crate::options::CONFIG_FILE) {
            Ok(Asked::Help(viewer)) => help(viewer.as_bytes()),
            _ => help(&[]),
        }
    }
    let start = match offscreen::from_command_line(host, &rest, crate::options::CONFIG_FILE) {
        Ok(Asked::Start(start)) => *start,
        Ok(Asked::Help(viewer)) => help(viewer.as_bytes()),
        Ok(Asked::Refused(why)) => {
            eprintln!("tuile: {why}");
            std::process::exit(EXIT_USAGE)
        }
        Err(why) => usage_error(&why),
    };
    match run(&options, start) {
        Ok(()) => std::process::exit(0),
        Err(error) => {
            // `run` is over, so the terminal is back on its main screen (its
            // guard is dropped). stderr is still the log's, though, where
            // `run` diverted it while the picture was up: printed there, the
            // reason left a session that ended at once with nothing on the
            // screen. Put it back, then say it.
            tracing::error!("{error:#}");
            crate::screen::restore_stderr();
            eprintln!("Error: {error:#}");
            std::process::exit(EXIT_FAILED)
        }
    }
}

fn help(viewer: &[u8]) -> ! {
    print!("{}", usage());
    let _ = std::io::stdout().write_all(viewer);
    std::process::exit(0)
}

fn usage_error(why: &str) -> ! {
    eprintln!("{why}\n\n{}", usage());
    std::process::exit(EXIT_USAGE)
}

/// The session: see the module.
fn run(options: &Options, mut start: OffscreenStart) -> anyhow::Result<()> {
    let log = open_log(options.log.as_deref())?;
    let mut guard = Guard::take(std::io::stdout(), ProcessModes).context("the terminal")?;
    crate::screen::give_back_on_panic();
    #[cfg(unix)]
    crate::screen::divert_stderr(&log).context("stderr")?;
    let answers = ask_the_terminal(options);
    let output = crate::probe::choose(
        &answers,
        &crate::probe::Hints::from_environment(),
        options.output,
        options.colours,
    );
    tracing::info!(?answers, output = output.name(), "the terminal");
    let mut ui = Ui {
        asked: options.stats,
        help: false,
        placed: Placed::new(output, measure(&answers), options.max_size, options.stats),
        credits: String::new(),
        panel: None,
        layers: Vec::new(),
        layer: 0,
        cursor: 0,
    };
    status(
        guard.out(),
        &ui.placed,
        &format!("starting the globe · {}", output.name()),
    )?;
    start.size = ui.placed.layout.frame;
    start.adapter = options.adapter;
    let mut viewer = OffscreenViewer::start(start).context("the viewer")?;
    let adapter = viewer.adapter().unwrap_or_else(|| "an adapter".to_owned());
    tracing::info!(%adapter, frame = ?ui.placed.layout.frame, "drawing");
    let mut stream = Stream {
        encoder: Encoder::new(output),
        pace: Pace::new(options.max_fps),
        stats: Stats::default(),
        last_end: Instant::now(),
        gap: EngineSplit::default(),
        bytes: Vec::new(),
        frame: Vec::new(),
        adapter,
        dump: options.dump_frames.clone(),
        last_size: (0, 0),
    };
    // The links of the command line, in order, as the window carries out a
    // link it opens; one it cannot do ends the session before it shows
    // anything more, by name. Only the action is logged, never the query.
    for link in &options.links {
        tracing::info!(action = %link_action(link), "a link of the command line");
        viewer
            .apply_link(link)
            .map_err(|why| anyhow::anyhow!("the link {} is refused: {why}", link_action(link)))?;
    }
    let ended = loop {
        let measured = Measured {
            output,
            answers: &answers,
            options,
        };
        let taking = Instant::now();
        let ended = take_gestures(&mut viewer, &mut ui, &mut stream, guard.out(), &measured)?;
        stream.gap.gestures += taking.elapsed();
        if let Some(why) = ended {
            break why;
        }
        refresh_credits(&mut viewer, &mut ui, &mut stream, guard.out(), &measured)?;
        refresh_panel(&viewer, &mut ui, &mut stream, guard.out())?;
        if stream.pace.due(Instant::now()) {
            match viewer.turn() {
                Some(picture) => stream.send(guard.out(), picture, &ui)?,
                None => stream.gap.add_turn(viewer.split()),
            }
        }
        if let Some(why) = viewer.ended() {
            break why;
        }
        let waiting = Instant::now();
        // A frame just drawn means the next is due: no wait for input in
        // between, unless a cap holds it back.
        let sleep = stream
            .pace
            .until_due(Instant::now())
            .unwrap_or_else(|| viewer.wake());
        crossterm::event::poll(sleep)?;
        stream.gap.poll += waiting.elapsed();
    };
    tracing::info!(ended, frames = stream.pace.frames, "the session ends");
    if stream.stats.frames > 0 {
        tracing::info!(adapter = %stream.adapter, "where the time went\n{}", stream.stats.report());
    }
    status(guard.out(), &ui.placed, "closing the session")?;
    // The last view, as a link that starts the next session from it.
    let link = viewer.link();
    drop(viewer);
    guard.give_back();
    crate::screen::restore_stderr();
    println!("{link}");
    // On the main screen, after the picture and after stderr is back (the
    // order of a failed start): where each frame's time went. On stderr,
    // never stdout, which stays free for what a script reads.
    if let Some(report) = exit_report(&stream) {
        let _ = writeln!(std::io::stderr(), "{report}");
    }
    Ok(())
}

/// What is written on stderr when the session ends: the output and adapter,
/// then the stages. Nothing when no frame was sent.
fn exit_report(stream: &Stream) -> Option<String> {
    (stream.stats.frames > 0).then(|| {
        format!(
            "{} on {}: {}",
            stream.encoder.output().name(),
            stream.adapter,
            stream.stats.report()
        )
    })
}

/// The log file, or nowhere.
fn open_log(path: Option<&Path>) -> anyhow::Result<std::fs::File> {
    let Some(path) = path else {
        return std::fs::OpenOptions::new()
            .write(true)
            .open(null_device())
            .context("the null device");
    };
    let file = std::fs::File::create(path).with_context(|| format!("{}", path.display()))?;
    let writer = file.try_clone()?;
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_ansi(false)
        .with_writer(std::sync::Mutex::new(writer))
        .init();
    Ok(file)
}

fn null_device() -> PathBuf {
    PathBuf::from(if cfg!(windows) { "NUL" } else { "/dev/null" })
}

#[cfg(unix)]
fn ask_the_terminal(options: &Options) -> crate::probe::Answers {
    crate::probe::ask(&mut crate::probe::Stdio, options.patience)
}

#[cfg(not(unix))]
fn ask_the_terminal(_options: &Options) -> crate::probe::Answers {
    crate::probe::Answers::default()
}

/// The terminal's cells and pixels: the kernel's window size, else what the
/// terminal answered.
fn measure(answers: &crate::probe::Answers) -> TerminalSize {
    let window = crossterm::terminal::window_size().ok();
    let (cols, rows) = window
        .as_ref()
        .map(|w| (w.columns, w.rows))
        .or_else(|| crossterm::terminal::size().ok())
        .unwrap_or((1, 1));
    let said = window
        .as_ref()
        .map(|w| (u32::from(w.width), u32::from(w.height)))
        .filter(|(w, h)| *w > 0 && *h > 0);
    let from_cells = answers
        .cell
        .map(|(w, h)| (w * u32::from(cols), h * u32::from(rows)));
    TerminalSize {
        cols,
        rows,
        pixels: said.or(answers.text_area).or(from_cells),
    }
}

/// Every gesture waiting, carried out; why the session ends, if one ends it.
/// What a new layout is made from on a resize.
struct Measured<'a> {
    output: Output,
    answers: &'a crate::probe::Answers,
    options: &'a Options,
}

/// What is on the screen besides the picture: the status the person asked
/// for, the help page, and where all of it sits.
struct Ui {
    asked: StatsMode,
    help: bool,
    placed: Placed,
    /// Whose pictures these are, as the application says: shown under the
    /// picture in every mode.
    credits: String,
    /// The panel open under the picture, if any: one at a time.
    panel: Option<Panel>,
    /// The imagery layers as the panel lists them, and the one drawn.
    layers: Vec<(String, String)>,
    layer: usize,
    /// The panel's line under the cursor.
    cursor: usize,
}

/// The panels: lists and tables in rows under the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Panel {
    Layers,
}

impl Ui {
    /// The layout for the terminal as it is now.
    fn place(&mut self, measured: &Measured<'_>, size: TerminalSize) {
        let wanted = match self.panel {
            Some(Panel::Layers) => chrome::picker_rows(self.layers.len()),
            None => 0,
        };
        self.placed = Placed::with_panel(
            measured.output,
            size,
            measured.options.max_size,
            self.asked,
            &self.credits,
            wanted,
        );
    }
}

fn take_gestures(
    viewer: &mut OffscreenViewer,
    ui: &mut Ui,
    stream: &mut Stream,
    out: &mut impl std::io::Write,
    measured: &Measured<'_>,
) -> anyhow::Result<Option<&'static str>> {
    while crossterm::event::poll(std::time::Duration::ZERO)? {
        let event = crossterm::event::read()?;
        let Some(gesture) = gesture_in(&event, ui.panel.is_some()) else {
            continue;
        };
        // Esc closes the help, then a panel, before it quits.
        if gesture == Gesture::Quit && is_escape(&event) && (ui.help || ui.panel.is_some()) {
            let close = if ui.help {
                Gesture::Help
            } else {
                Gesture::NextPanel
            };
            carry_out(viewer, ui, stream, out, close, measured)?;
            continue;
        }
        if gesture == Gesture::Quit {
            return Ok(Some("the person quit"));
        }
        carry_out(viewer, ui, stream, out, gesture, measured)?;
    }
    Ok(None)
}

fn is_escape(event: &crossterm::event::Event) -> bool {
    matches!(event, crossterm::event::Event::Key(k) if k.code == crossterm::event::KeyCode::Esc)
}

fn carry_out(
    viewer: &mut OffscreenViewer,
    ui: &mut Ui,
    stream: &mut Stream,
    out: &mut impl std::io::Write,
    gesture: Gesture,
    measured: &Measured<'_>,
) -> anyhow::Result<()> {
    // Under the help page the globe is not touched, but a button let go is
    // always let go.
    if ui.help
        && !matches!(
            gesture,
            Gesture::Help | Gesture::Stats | Gesture::Resize(..) | Gesture::Release(_)
        )
    {
        return Ok(());
    }
    let layout = ui.placed.layout;
    let at = |cell: (u16, u16)| layout.pixel_of(cell.0, cell.1);
    let centre = (
        f64::from(layout.frame.0) * 0.5,
        f64::from(layout.frame.1) * 0.5,
    );
    match gesture {
        Gesture::Press(button, cell) => viewer.press(button, at(cell)),
        Gesture::Release(button) => viewer.release(button),
        Gesture::MoveTo(cell) => viewer.move_to(at(cell)),
        Gesture::Wheel(lines, cell) => viewer.wheel(lines, cell.map_or(centre, at)),
        Gesture::Pan(x, y) => viewer.pan((x, y)),
        Gesture::Tilt(radians) => viewer.tilt(radians),
        Gesture::Turn(radians) => viewer.turn_heading(radians),
        Gesture::Key(key) => viewer.key(key),
        Gesture::Help => {
            ui.help = !ui.help;
            stream.show(out, ui, !ui.help)?;
        }
        Gesture::Layers | Gesture::NextPanel => {
            ui.panel = match ui.panel {
                None => Some(Panel::Layers),
                Some(Panel::Layers) => None,
            };
            if ui.panel.is_some() {
                ui.layers = viewer.layers();
                ui.layer = viewer.layer();
                ui.cursor = ui.layer;
            }
            relayout(viewer, ui, stream, out, measured)?;
        }
        Gesture::Panel(action) => {
            panel_key(viewer, ui, action);
            relayout(viewer, ui, stream, out, measured)?;
        }
        Gesture::Stats => {
            ui.asked = ui.asked.next();
            place(viewer, ui, measured);
            stream.show(out, ui, false)?;
        }
        Gesture::Resize(cols, rows) => {
            let size = TerminalSize {
                cols,
                rows,
                ..measure(measured.answers)
            };
            ui.place(measured, size);
            viewer.resize(ui.placed.layout.frame);
            stream.show(out, ui, false)?;
        }
        Gesture::Quit => {}
    }
    Ok(())
}

/// What a key does in the layers panel: the cursor moves, or a layer is
/// chosen through the shared `imagery?name=` action and the panel closes (the
/// credits rows say whose pictures these now are).
fn panel_key(viewer: &mut OffscreenViewer, ui: &mut Ui, action: PanelAction) {
    let last = ui.layers.len().saturating_sub(1);
    let chosen = match action {
        PanelAction::Up => {
            ui.cursor = ui.cursor.saturating_sub(1);
            None
        }
        PanelAction::Down => {
            ui.cursor = (ui.cursor + 1).min(last);
            None
        }
        PanelAction::Apply => Some(ui.cursor),
        PanelAction::Pick(n) => (n <= last).then_some(n),
    };
    if let Some(index) = chosen {
        match viewer.use_layer(index) {
            Ok(()) => ui.panel = None,
            Err(why) => tracing::warn!("the layer was not changed: {why}"),
        }
    }
}

/// The layout again, for a panel opened or closed: the engine's frame is
/// resized when the picture's size changed, and the screen is shown at once
/// (the last frame rescaled until the engine's own arrives).
fn relayout(
    viewer: &mut OffscreenViewer,
    ui: &mut Ui,
    stream: &mut Stream,
    out: &mut impl std::io::Write,
    measured: &Measured<'_>,
) -> anyhow::Result<()> {
    let before = ui.placed.layout.frame;
    ui.place(measured, measure(measured.answers));
    if ui.placed.layout.frame != before {
        viewer.resize(ui.placed.layout.frame);
    }
    stream.show(out, ui, false)
}

/// The layer drawn, when the panel shows it: a layer chosen by a link or
/// the `i` key moves the mark.
fn refresh_panel(
    viewer: &OffscreenViewer,
    ui: &mut Ui,
    stream: &mut Stream,
    out: &mut impl std::io::Write,
) -> anyhow::Result<()> {
    if ui.panel.is_none() || viewer.layer() == ui.layer {
        return Ok(());
    }
    ui.layer = viewer.layer();
    stream.show(out, ui, false)
}

/// The layout for the stats now asked, on the terminal as it is.
fn place(viewer: &mut OffscreenViewer, ui: &mut Ui, measured: &Measured<'_>) {
    let size = measure(measured.answers);
    ui.place(measured, size);
    viewer.resize(ui.placed.layout.frame);
}

/// The credits as the application says them now; when they changed, they
/// are laid out again (the picture gives or takes a row) and drawn at once.
fn refresh_credits(
    viewer: &mut OffscreenViewer,
    ui: &mut Ui,
    stream: &mut Stream,
    out: &mut impl std::io::Write,
    measured: &Measured<'_>,
) -> anyhow::Result<()> {
    let credits = viewer.credits();
    if credits == ui.credits {
        return Ok(());
    }
    ui.credits = credits;
    let before = ui.placed.layout.frame;
    ui.place(measured, measure(measured.answers));
    if ui.placed.layout.frame != before {
        viewer.resize(ui.placed.layout.frame);
    }
    stream.show(out, ui, false)
}

/// The action a link names, for a message or the log: never its query.
fn link_action(link: &str) -> String {
    let rest = link.split_once(':').map_or(link, |(_, rest)| rest);
    let rest = rest.trim_start_matches('/');
    rest.split(['?', '/']).next().unwrap_or("").to_owned()
}

/// Frames on their way to the terminal.
struct Stream {
    encoder: Encoder,
    pace: Pace,
    /// Where each frame's time went, over the last frames.
    stats: Stats,
    /// When the last frame's write ended (the session's start before any).
    last_end: Instant,
    /// What the engine has spent since the last frame, turn by turn.
    gap: EngineSplit,
    /// The bytes of a frame, reused.
    bytes: Vec<u8>,
    /// The frame, made opaque, reused.
    frame: Vec<u8>,
    adapter: String,
    dump: Option<PathBuf>,
    /// The size of `frame`.
    last_size: (u32, u32),
}

impl Stream {
    /// The status line's text.
    fn status_text(&self) -> String {
        format!(
            "{} · {} · ? help · q quits",
            self.encoder.output().name(),
            self.stats.status()
        )
    }

    /// The report the full status shows; nothing otherwise.
    fn report(&self, ui: &Ui) -> String {
        match ui.placed.stats {
            StatsMode::Full => self.stats.report(),
            _ => String::new(),
        }
    }

    /// The screen as `ui` says it, at once: the rows under the picture
    /// erased and drawn again, the help page if it is up, else the last
    /// frame written again (rescaled when the picture's size changed, until
    /// the engine's next one arrives). One synchronized update.
    fn show(
        &mut self,
        out: &mut impl std::io::Write,
        ui: &Ui,
        help_was_up: bool,
    ) -> anyhow::Result<()> {
        let placed = &ui.placed;
        self.bytes.clear();
        self.bytes.extend_from_slice(BEGIN_FRAME);
        if ui.help {
            chrome::draw_help(&mut self.bytes, placed, self.encoder.output(), &ui.credits);
        } else if self.last_size != (0, 0) {
            // The last frame, at the size the picture is now: the engine's
            // own when it has that size, else that frame rescaled, shown
            // until the engine's arrives — a picture is never replaced by a
            // blank.
            let pixels = if self.last_size == placed.layout.frame {
                None
            } else {
                Some(chrome::rescaled(
                    &self.frame,
                    self.last_size,
                    placed.layout.frame,
                ))
            };
            let frame = Frame {
                rgba: pixels.as_deref().unwrap_or(&self.frame),
                size: placed.layout.frame,
            };
            let span = Span {
                cols: placed.layout.cols,
                rows: placed.layout.rows,
            };
            self.encoder.encode(frame, span, &mut self.bytes)?;
        } else if help_was_up {
            chrome::blank_picture(&mut self.bytes, placed);
        }
        let (line, report) = (self.status_text(), self.report(ui));
        chrome::draw_credits(&mut self.bytes, placed, &ui.credits);
        if let Some(Panel::Layers) = ui.panel {
            chrome::draw_picker(
                &mut self.bytes,
                placed,
                &chrome::Picker {
                    layers: &ui.layers,
                    current: ui.layer,
                    cursor: ui.cursor,
                },
            );
        }
        chrome::draw_status(&mut self.bytes, placed, &line, &report);
        self.bytes.extend_from_slice(END_FRAME);
        out.write_all(&self.bytes)?;
        out.flush()?;
        Ok(())
    }

    /// Sends a finished frame over the last one, with the status line, as
    /// one synchronized update. Under the help page the frame is only kept,
    /// to be drawn when the page goes.
    fn send(
        &mut self,
        out: &mut impl std::io::Write,
        picture: offscreen::Picture<'_>,
        ui: &Ui,
    ) -> anyhow::Result<()> {
        let layout = &ui.placed.layout;
        if ui.help {
            opaque(picture.pixels, &mut self.frame);
            self.last_size = picture.size;
            return Ok(());
        }
        let began = Instant::now();
        self.gap.add_turn(picture.split);
        opaque(picture.pixels, &mut self.frame);
        self.last_size = picture.size;
        let frame = Frame {
            rgba: &self.frame,
            size: picture.size,
        };
        self.bytes.clear();
        self.bytes.extend_from_slice(BEGIN_FRAME);
        let span = Span {
            cols: layout.cols,
            rows: layout.rows,
        };
        self.encoder.encode(frame, span, &mut self.bytes)?;
        let (line, report) = (self.status_text(), self.report(ui));
        chrome::draw_credits(&mut self.bytes, &ui.placed, &ui.credits);
        chrome::draw_status(&mut self.bytes, &ui.placed, &line, &report);
        self.bytes.extend_from_slice(END_FRAME);
        let encoded = Instant::now();
        out.write_all(&self.bytes)?;
        out.flush()?;
        let written = Instant::now();
        let stages = self.encoder.stages();
        let times = FrameTimes {
            // The picture was ready when this call began.
            engine: began.saturating_duration_since(self.last_end),
            encode: encoded - began,
            compress: stages.compress,
            base64: stages.base64,
            write: written - encoded,
            bytes: self.bytes.len(),
            size: frame.size,
            interval: (self.pace.frames > 0).then(|| written - self.last_end),
            split: std::mem::take(&mut self.gap),
        };
        self.last_end = written;
        self.pace.note(written);
        self.stats.note(times);
        tracing::info!(
            target: "tuile_terminal::frame",
            n = self.pace.frames,
            output = self.encoder.output().name(),
            width = frame.size.0,
            height = frame.size.1,
            bytes = times.bytes,
            engine_ms = times.engine.as_secs_f64() * 1e3,
            encode_ms = times.encode.as_secs_f64() * 1e3,
            zlib_ms = times.compress.as_secs_f64() * 1e3,
            base64_ms = times.base64.as_secs_f64() * 1e3,
            write_ms = times.write.as_secs_f64() * 1e3,
            "frame sent"
        );
        if let Some(dir) = &self.dump {
            dump(dir, self.pace.frames, frame)?;
        }
        Ok(())
    }
}

/// `pixels` with every alpha full: the terminal composites nothing.
fn opaque(pixels: &[u8], into: &mut Vec<u8>) {
    into.clear();
    into.extend_from_slice(pixels);
    for alpha in into.iter_mut().skip(3).step_by(4) {
        *alpha = u8::MAX;
    }
}

fn dump(dir: &Path, n: u64, frame: Frame<'_>) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    let png = crate::encode::png_of(frame)?;
    std::fs::write(dir.join(format!("engine-{n:05}.png")), png)?;
    Ok(())
}

/// Writes a status line on its own, outside a frame.
fn status(out: &mut impl std::io::Write, placed: &Placed, text: &str) -> std::io::Result<()> {
    let mut bytes = Vec::new();
    chrome::draw_status(&mut bytes, placed, text, "");
    out.write_all(&bytes)?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::Output;
    use crate::stats::FrameTimes;

    fn stream() -> Stream {
        Stream {
            encoder: Encoder::new(Output::ApcGraphics),
            pace: Pace::new(None),
            stats: Stats::default(),
            last_end: Instant::now(),
            gap: EngineSplit::default(),
            bytes: Vec::new(),
            frame: Vec::new(),
            adapter: "a test adapter".to_owned(),
            dump: None,
            last_size: (0, 0),
        }
    }

    /// No frame, no report; with frames, the output, the adapter and a line
    /// for every stage: what `run` writes to stderr once the terminal is
    /// back.
    #[test]
    fn the_exit_report_names_the_output_and_the_stages() {
        let mut stream = stream();
        assert_eq!(exit_report(&stream), None);
        stream.stats.note(FrameTimes {
            size: (640, 480),
            ..FrameTimes::default()
        });
        let report = exit_report(&stream).expect("a report");
        assert!(
            report.starts_with("APC graphics on a test adapter: "),
            "{report}"
        );
        assert!(report.contains("write blocked") && report.contains("640x480"));
    }
}
