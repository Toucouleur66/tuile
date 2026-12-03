// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The terminal viewer run under a pseudo-terminal, as a person would run
//! it — and looked at through what it wrote.
//!
//! The pseudo-terminal answers the viewer's probe as the terminal named by
//! `--answer` would (`apc`, `sixel`, `osc`, or `silent`: nothing), then
//! plays a session: the first frames settle, the wheel zooms in, the left
//! button drags, Page Up tilts, `q` quits. At the end of each phase the
//! bytes written so far are replayed through `tuile_terminal::replay` into
//! `terminal-<name>-<phase>.png` — the picture a terminal would show — and
//! the engine's last frame of the phase (the viewer's `--dump-frames`) is
//! copied beside it as `engine-<name>-<phase>.png`. After the quit, the
//! replay says whether the terminal was given back.
//!
//! ```text
//! cargo run -p tuile-terminal --example pty_session -- \
//!     --bin target/debug/examples/terminal --out captures --name cells \
//!     --cols 120 --rows 40 --cell 10x20 --answer silent -- --lon 10 --lat 0
//! ```

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, PtySize};
use tuile_terminal::encode::Frame;
use tuile_terminal::replay::Replay;

/// The end of a frame: synchronized output off.
const END_FRAME: &[u8] = b"\x1b[?2026l";
/// The probe's last question.
const DEVICE_ATTRIBUTES: &[u8] = b"\x1b[c";

struct Args {
    bin: PathBuf,
    out: PathBuf,
    name: String,
    cols: u16,
    rows: u16,
    cell: (u32, u32),
    answer: String,
    /// A phase is settled when no frame has come for this long.
    quiet: Duration,
    /// …or after this long, whatever.
    cap: Duration,
    rest: Vec<String>,
}

fn args() -> Result<Args, String> {
    let mut a = Args {
        bin: PathBuf::new(),
        out: PathBuf::from("captures"),
        name: "run".into(),
        cols: 120,
        rows: 40,
        cell: (10, 20),
        answer: "silent".into(),
        quiet: Duration::from_secs(4),
        cap: Duration::from_secs(240),
        rest: Vec::new(),
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut v = || it.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--bin" => a.bin = v()?.into(),
            "--out" => a.out = v()?.into(),
            "--name" => a.name = v()?,
            "--cols" => a.cols = v()?.parse().map_err(|e| format!("{e}"))?,
            "--rows" => a.rows = v()?.parse().map_err(|e| format!("{e}"))?,
            "--cell" => {
                let text = v()?;
                let (w, h) = text.split_once('x').ok_or("--cell WxH")?;
                a.cell = (
                    w.parse().map_err(|e| format!("{e}"))?,
                    h.parse().map_err(|e| format!("{e}"))?,
                );
            }
            "--answer" => a.answer = v()?,
            "--quiet-s" => a.quiet = Duration::from_secs(v()?.parse().map_err(|e| format!("{e}"))?),
            "--cap-s" => a.cap = Duration::from_secs(v()?.parse().map_err(|e| format!("{e}"))?),
            "--" => {
                a.rest = it.by_ref().collect();
            }
            other => return Err(format!("unknown flag {other}")),
        }
    }
    Ok(a)
}

/// What a terminal of each kind answers to the probe.
fn answers(kind: &str, args: &Args) -> Vec<u8> {
    let (w, h) = (
        u32::from(args.cols) * args.cell.0,
        u32::from(args.rows) * args.cell.1,
    );
    let sizes = format!("\x1b[4;{h};{w}t\x1b[6;{};{}t", args.cell.1, args.cell.0);
    match kind {
        "apc" => format!("\x1b_Gi=31;OK\x1b\\{sizes}\x1b[?62;22c").into_bytes(),
        "sixel" => format!("{sizes}\x1b[?62;4;22c").into_bytes(),
        "osc" => format!("{sizes}\x1bP>|WezTerm 20240203\x1b\\\x1b[?62;22c").into_bytes(),
        _ => Vec::new(),
    }
}

struct Session {
    heard: Arc<Mutex<Vec<u8>>>,
    writer: Box<dyn std::io::Write + Send>,
    args: Args,
    dump: PathBuf,
    report: Vec<String>,
}

impl Session {
    fn heard(&self) -> Vec<u8> {
        self.heard.lock().map(|h| h.clone()).unwrap_or_default()
    }

    fn frames(&self) -> usize {
        count(&self.heard(), END_FRAME)
    }

    fn send(&mut self, bytes: &[u8]) {
        let _ = self.writer.write_all(bytes);
        let _ = self.writer.flush();
    }

    /// Waits until a frame newer than `since` has come and none has for
    /// the quiet time — or the cap.
    fn settle(&self, since: usize) -> usize {
        let began = Instant::now();
        let (mut last, mut changed) = (self.frames(), Instant::now());
        loop {
            std::thread::sleep(Duration::from_millis(100));
            let now = self.frames();
            if now != last {
                (last, changed) = (now, Instant::now());
            }
            let quiet = changed.elapsed() >= self.args.quiet;
            if (now > since && quiet) || began.elapsed() >= self.args.cap {
                return now;
            }
        }
    }

    /// The replay of everything written so far, and the engine's last
    /// frame, under `phase`'s name.
    fn snapshot(&mut self, phase: &str) {
        let heard = self.heard();
        let mut terminal = Replay::new(self.args.cols, self.args.rows, self.args.cell);
        terminal.feed(&heard);
        let (rgba, size) = terminal.picture();
        let name = &self.args.name;
        let shown = self.args.out.join(format!("terminal-{name}-{phase}.png"));
        write_png(&shown, &rgba, size);
        if let Some(engine) = newest(&self.dump) {
            let _ = std::fs::copy(
                &engine,
                self.args.out.join(format!("engine-{name}-{phase}.png")),
            );
        }
        self.report.push(format!(
            "{phase}: {} frames, {} bytes so far, replay problems {:?}",
            count(&heard, END_FRAME),
            heard.len(),
            terminal.problems
        ));
    }
}

fn count(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|w| *w == needle)
        .count()
}

fn newest(dir: &Path) -> Option<PathBuf> {
    let mut frames: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "png"))
        .collect();
    frames.sort();
    frames.pop()
}

fn write_png(path: &Path, rgba: &[u8], size: (u32, u32)) {
    match tuile_terminal::encode::png_of(Frame { rgba, size }) {
        Ok(png) => {
            let _ = std::fs::write(path, png);
        }
        Err(e) => eprintln!("{}: {e}", path.display()),
    }
}

/// An SGR mouse report: button code, cell (1-based), pressed or let go.
fn mouse(code: u32, (col, row): (u16, u16), pressed: bool) -> Vec<u8> {
    format!(
        "\x1b[<{code};{col};{row}{}",
        if pressed { 'M' } else { 'm' }
    )
    .into_bytes()
}

const LEFT: u32 = 0;
const LEFT_DRAG: u32 = 32;
const WHEEL_UP: u32 = 64;
const PAGE_UP: &[u8] = b"\x1b[5~";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = args()?;
    std::fs::create_dir_all(&args.out)?;
    let dump = args.out.join(format!("dump-{}", args.name));
    let _ = std::fs::remove_dir_all(&dump);
    let pty = portable_pty::native_pty_system();
    let pair = pty.openpty(PtySize {
        rows: args.rows,
        cols: args.cols,
        pixel_width: (u32::from(args.cols) * args.cell.0) as u16,
        pixel_height: (u32::from(args.rows) * args.cell.1) as u16,
    })?;
    let mut command = CommandBuilder::new(&args.bin);
    // A pty's child starts in the home directory unless told otherwise; the
    // relative paths it is given are this process's.
    command.cwd(std::env::current_dir()?);
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    command.args(["--dump-frames".into(), dump.display().to_string()]);
    command.args([
        "--log".into(),
        args.out
            .join(format!("log-{}.txt", args.name))
            .display()
            .to_string(),
    ]);
    command.args(&args.rest);
    let mut child = pair.slave.spawn_command(command)?;
    drop(pair.slave);
    let heard = Arc::new(Mutex::new(Vec::new()));
    let mut reader = pair.master.try_clone_reader()?;
    let into = Arc::clone(&heard);
    std::thread::spawn(move || {
        let mut buf = [0u8; 1 << 16];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            if let Ok(mut h) = into.lock() {
                h.extend_from_slice(&buf[..n]);
            }
        }
    });
    let writer = pair.master.take_writer()?;
    let mut s = Session {
        heard,
        writer,
        args,
        dump,
        report: Vec::new(),
    };
    let began = Instant::now();
    while count(&s.heard(), DEVICE_ATTRIBUTES) == 0 && began.elapsed() < s.args.cap {
        std::thread::sleep(Duration::from_millis(20));
    }
    let reply = answers(&s.args.answer, &s.args);
    s.send(&reply);
    let centre = (s.args.cols / 2, s.args.rows / 2);
    // The relief the scene opens on lies in the lower part of the frame,
    // the plain above it is one flat colour: the gestures aim at the relief.
    let relief = (s.args.cols / 3, s.args.rows * 7 / 8);

    let n = s.settle(0);
    s.snapshot("start");

    // Drag the relief up to the middle of the screen.
    s.send(&mouse(LEFT, relief, true));
    let rise = relief.1 - centre.1;
    for step in 1..=rise {
        s.send(&mouse(LEFT_DRAG, (relief.0, relief.1 - step), true));
        std::thread::sleep(Duration::from_millis(40));
    }
    s.send(&mouse(LEFT, (relief.0, centre.1), false));
    let n = s.settle(n);
    s.snapshot("pan");

    // Zoom in on it.
    for _ in 0..3 {
        s.send(&mouse(WHEEL_UP, (relief.0, centre.1), true));
        std::thread::sleep(Duration::from_millis(150));
    }
    let n = s.settle(n);
    s.snapshot("zoom");

    for _ in 0..6 {
        s.send(PAGE_UP);
        std::thread::sleep(Duration::from_millis(150));
    }
    s.settle(n);
    s.snapshot("tilt");

    s.send(b"q");
    let quit = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if quit.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            break None;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    std::thread::sleep(Duration::from_millis(300));
    let heard = s.heard();
    let mut terminal = Replay::new(s.args.cols, s.args.rows, s.args.cell);
    terminal.feed(&heard);
    s.report.push(format!(
        "quit: exit {:?}, terminal given back: {}, {} bytes in all",
        status.map(|s| s.exit_code()),
        terminal.given_back(),
        heard.len()
    ));
    std::fs::write(
        s.args.out.join(format!("bytes-{}.bin", s.args.name)),
        &heard,
    )?;
    let report = s.report.join("\n");
    std::fs::write(
        s.args.out.join(format!("summary-{}.txt", s.args.name)),
        &report,
    )?;
    println!("{report}");
    Ok(())
}
