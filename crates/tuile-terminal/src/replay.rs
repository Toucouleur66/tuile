// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What a terminal would show, rebuilt from the bytes sent to it.
//!
//! The cells go through `vt100`, a terminal emulator of its own (cursor,
//! colours, the alternate screen, the modes), not through this crate's
//! encoder read backwards. The images it does not keep are taken out of the
//! stream before it: APC graphics transmissions (base64, zlib, RGBA),
//! OSC 1337 inline images (base64 PNG) and sixel (decoded by `icy_sixel`),
//! each placed where the emulator's cursor was when it arrived, over the
//! cells it says. The picture is the cells drawn at a stated cell size —
//! `▀` as its two colours, any other glyph as a block of its colour, which
//! marks text without drawing it — with the images over them.
//!
//! This is how a run under a pseudo-terminal is looked at, and how a test
//! holds an encoder to the picture it was given.

use std::io::Read as _;
use std::num::NonZeroU16;

use base64::Engine as _;

/// A picture: tightly packed RGBA8 and its size.
pub type Picture = (Vec<u8>, (u32, u32));

/// The default colours of the emulated terminal.
const DEFAULT_FOREGROUND: [u8; 3] = [229, 229, 229];
const DEFAULT_BACKGROUND: [u8; 3] = [0, 0, 0];

/// The share of a text cell's side its glyph's block takes.
const GLYPH_SHARE: f64 = 0.5;

/// Where an image covers.
#[derive(Debug, Clone, Copy)]
enum Area {
    /// Stretched over cells.
    Cells { cols: u32, rows: u32 },
    /// At its own pixels.
    Pixels,
}

#[derive(Debug, Clone)]
struct Shown {
    id: Option<u32>,
    /// Row and column of its top-left cell.
    at: (u16, u16),
    area: Area,
    rgba: Vec<u8>,
    size: (u32, u32),
}

/// An APC graphics transmission whose chunks are still arriving.
#[derive(Debug, Default)]
struct Arriving {
    keys: Vec<(String, String)>,
    data: Vec<u8>,
}

impl Arriving {
    fn key(&self, name: &str) -> Option<&str> {
        self.keys
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn number(&self, name: &str) -> Option<u32> {
        self.key(name).and_then(|v| v.parse().ok())
    }
}

/// A terminal, fed bytes.
pub struct Replay {
    terminal: vt100::Parser,
    cell: (u32, u32),
    images: Vec<Shown>,
    arriving: Option<Arriving>,
    /// The tail of the last feed: a sequence not finished yet.
    carry: Vec<u8>,
    /// What could not be read, said once each.
    pub problems: Vec<String>,
}

impl Replay {
    /// A terminal of `cols` × `rows` cells, each `cell` pixels.
    pub fn new(cols: u16, rows: u16, cell: (u32, u32)) -> Self {
        let n = |v: u16| NonZeroU16::new(v.max(1)).unwrap_or(NonZeroU16::MIN);
        Self {
            terminal: vt100::Parser::new(n(rows), n(cols), 0),
            cell,
            images: Vec::new(),
            arriving: None,
            carry: Vec::new(),
            problems: Vec::new(),
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        let mut stream = std::mem::take(&mut self.carry);
        stream.extend_from_slice(bytes);
        let mut rest: &[u8] = &stream;
        while let Some(start) = next_string(rest) {
            self.terminal.process(&rest[..start]);
            let Some((body, end)) = string_body(&rest[start..]) else {
                self.carry = rest[start..].to_vec();
                return;
            };
            self.string(rest[start + 1], body, &rest[start..start + end]);
            rest = &rest[start + end..];
        }
        self.terminal.process(rest);
    }

    /// Every cell as the terminal holds it, text and colours: two screens
    /// are the same when these bytes are.
    pub fn screen_state(&self) -> String {
        self.terminal.screen().contents_formatted()
    }

    /// The text of the screen, a line to a row.
    pub fn text(&self) -> String {
        self.terminal.screen().contents()
    }

    /// Whether any image is on screen.
    pub fn has_images(&self) -> bool {
        !self.images.is_empty()
    }

    /// Whether the terminal was given back: the main screen, the cursor
    /// shown, no mouse reports, no image left.
    pub fn given_back(&self) -> bool {
        let screen = self.terminal.screen();
        !screen.alternate_screen()
            && !screen.hide_cursor()
            && screen.mouse_protocol_mode() == vt100::MouseProtocolMode::None
            && self.images.is_empty()
    }

    /// The picture on screen now.
    pub fn picture(&self) -> Picture {
        let screen = self.terminal.screen();
        let (rows, cols) = screen.size();
        let size = (
            u32::from(cols.get()) * self.cell.0,
            u32::from(rows.get()) * self.cell.1,
        );
        let mut canvas = Canvas::new(size);
        for row in 0..rows.get() {
            for col in 0..cols.get() {
                if let Some(cell) = screen.cell(row, col) {
                    self.draw_cell(&mut canvas, (row, col), cell);
                }
            }
        }
        for image in &self.images {
            self.draw_image(&mut canvas, image);
        }
        (canvas.rgba, size)
    }

    fn draw_cell(&self, canvas: &mut Canvas, (row, col): (u16, u16), cell: &vt100::Cell) {
        let (w, h) = self.cell;
        let (x, y) = (u32::from(col) * w, u32::from(row) * h);
        let (mut fg, mut bg) = (
            rgb(cell.fgcolor(), DEFAULT_FOREGROUND),
            rgb(cell.bgcolor(), DEFAULT_BACKGROUND),
        );
        if cell.inverse() {
            std::mem::swap(&mut fg, &mut bg);
        }
        canvas.fill((x, y), (w, h), bg);
        match cell.contents() {
            "\u{2580}" => canvas.fill((x, y), (w, h / 2), fg),
            "" | " " => {}
            _ => {
                let (gw, gh) = (
                    (f64::from(w) * GLYPH_SHARE) as u32,
                    (f64::from(h) * GLYPH_SHARE) as u32,
                );
                canvas.fill((x + (w - gw) / 2, y + (h - gh) / 2), (gw, gh), fg);
            }
        }
    }

    fn draw_image(&self, canvas: &mut Canvas, image: &Shown) {
        let origin = (
            u32::from(image.at.1) * self.cell.0,
            u32::from(image.at.0) * self.cell.1,
        );
        let target = match image.area {
            Area::Cells { cols, rows } => (cols * self.cell.0, rows * self.cell.1),
            Area::Pixels => image.size,
        };
        canvas.blit(origin, target, &image.rgba, image.size);
    }

    fn string(&mut self, kind: u8, body: &[u8], whole: &[u8]) {
        match kind {
            b'_' if body.first() == Some(&b'G') => self.graphics(&body[1..]),
            b']' if body.starts_with(b"1337;File=") => self.inline_image(&body[10..]),
            b'P' if is_sixel(body) => self.sixel(whole),
            // Anything else is the emulator's to read.
            _ => self.terminal.process(whole),
        }
    }

    fn cursor(&self) -> (u16, u16) {
        self.terminal.screen().cursor_position()
    }

    fn graphics(&mut self, body: &[u8]) {
        let (keys, data) = split_once(body, b';');
        let keys: Vec<(String, String)> = String::from_utf8_lossy(keys)
            .split(',')
            .filter_map(|kv| kv.split_once('='))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        let starts = keys.iter().any(|(k, _)| k == "a" || k == "f");
        let mut arriving = match self.arriving.take() {
            Some(mut a) if !starts => {
                // A chunk says only whether more follow.
                a.keys.retain(|(k, _)| k != "m");
                a.keys
                    .extend(keys.iter().filter(|(k, _)| k == "m").cloned());
                a
            }
            _ => Arriving {
                keys,
                data: Vec::new(),
            },
        };
        arriving.data.extend_from_slice(data);
        if arriving.key("m") == Some("1") {
            self.arriving = Some(arriving);
            return;
        }
        match arriving.key("a") {
            Some("d") => self.delete(&arriving),
            Some("q") => {}
            _ => self.place_transmitted(&arriving),
        }
    }

    fn delete(&mut self, command: &Arriving) {
        match command.key("d") {
            Some("A" | "a") | None => self.images.clear(),
            Some(_) => {
                let id = command.number("i");
                self.images.retain(|image| image.id != id);
            }
        }
    }

    fn place_transmitted(&mut self, image: &Arriving) {
        let Some(rgba) = self.payload(image) else {
            return;
        };
        let size = (
            image.number("s").unwrap_or(0),
            image.number("v").unwrap_or(0),
        );
        if rgba.len() != size.0 as usize * size.1 as usize * 4 {
            self.problem::<()>(format!(
                "an APC graphics image of {}×{} carries {} bytes",
                size.0,
                size.1,
                rgba.len()
            ));
            return;
        }
        let area = match (image.number("c"), image.number("r")) {
            (Some(cols), Some(rows)) => Area::Cells { cols, rows },
            _ => Area::Pixels,
        };
        let id = image.number("i");
        // An image sent under a number the terminal holds replaces it.
        self.images.retain(|shown| id.is_none() || shown.id != id);
        self.images.push(Shown {
            id,
            at: self.cursor(),
            area,
            rgba,
            size,
        });
    }

    /// An APC graphics payload, as RGBA.
    fn payload(&mut self, image: &Arriving) -> Option<Vec<u8>> {
        let bytes = match base64::engine::general_purpose::STANDARD.decode(&image.data) {
            Ok(bytes) => bytes,
            Err(e) => return self.problem(format!("APC graphics base64: {e}")),
        };
        let bytes = if image.key("o") == Some("z") {
            let mut inflated = Vec::new();
            if let Err(e) = flate2::read::ZlibDecoder::new(&bytes[..]).read_to_end(&mut inflated) {
                return self.problem(format!("APC graphics zlib: {e}"));
            }
            inflated
        } else {
            bytes
        };
        match image.key("f") {
            Some("24") => Some(rgb_to_rgba(&bytes)),
            _ => Some(bytes),
        }
    }

    fn inline_image(&mut self, body: &[u8]) {
        let (args, data) = split_once(body, b':');
        let args = String::from_utf8_lossy(args).into_owned();
        let number = |name: &str| {
            args.split(';')
                .filter_map(|kv| kv.split_once('='))
                .find(|(k, _)| *k == name)
                .and_then(|(_, v)| v.parse::<u32>().ok())
        };
        let png = match base64::engine::general_purpose::STANDARD.decode(data) {
            Ok(png) => png,
            Err(e) => {
                self.problem::<()>(format!("OSC inline image base64: {e}"));
                return;
            }
        };
        let Some((rgba, size)) = decode_png(&png) else {
            self.problem::<()>("OSC inline image: not a PNG this replay reads".to_owned());
            return;
        };
        let area = match (number("width"), number("height")) {
            (Some(cols), Some(rows)) => Area::Cells { cols, rows },
            _ => Area::Pixels,
        };
        self.show_anonymous(Shown {
            id: None,
            at: self.cursor(),
            area,
            rgba,
            size,
        });
    }

    /// An image without a number covers whatever was put at the same cell
    /// before it: that one is gone from the screen.
    fn show_anonymous(&mut self, image: Shown) {
        self.images
            .retain(|shown| shown.id.is_some() || shown.at != image.at);
        self.images.push(image);
    }

    fn sixel(&mut self, whole: &[u8]) {
        match icy_sixel::SixelImage::decode(whole) {
            Ok(image) => {
                let size = (image.width as u32, image.height as u32);
                let at = self.cursor();
                self.show_anonymous(Shown {
                    id: None,
                    at,
                    area: Area::Pixels,
                    rgba: image.pixels,
                    size,
                });
            }
            Err(e) => {
                self.problem::<()>(format!("sixel: {e}"));
            }
        }
    }

    fn problem<T>(&mut self, said: String) -> Option<T> {
        if !self.problems.contains(&said) {
            self.problems.push(said);
        }
        None
    }
}

/// Where the next APC, OSC or DCS string begins.
fn next_string(bytes: &[u8]) -> Option<usize> {
    bytes
        .windows(2)
        .position(|w| w[0] == 0x1b && matches!(w[1], b'_' | b']' | b'P'))
}

/// A string's body (after `ESC x`, before its terminator) and its whole
/// length; `None` while its terminator has not arrived.
fn string_body(bytes: &[u8]) -> Option<(&[u8], usize)> {
    let osc = bytes.get(1) == Some(&b']');
    let mut i = 2;
    while i < bytes.len() {
        match bytes[i] {
            0x07 if osc => return Some((&bytes[2..i], i + 1)),
            0x1b if bytes.get(i + 1) == Some(&b'\\') => return Some((&bytes[2..i], i + 2)),
            0x1b if i + 1 == bytes.len() => return None,
            _ => i += 1,
        }
    }
    None
}

/// A DCS whose parameters end in `q`: sixel.
fn is_sixel(body: &[u8]) -> bool {
    body.iter()
        .find(|b| !(b.is_ascii_digit() || **b == b';'))
        .is_some_and(|b| *b == b'q')
}

fn split_once(bytes: &[u8], at: u8) -> (&[u8], &[u8]) {
    match bytes.iter().position(|b| *b == at) {
        Some(i) => (&bytes[..i], &bytes[i + 1..]),
        None => (bytes, &[]),
    }
}

fn rgb(colour: vt100::Color, default: [u8; 3]) -> [u8; 3] {
    match colour {
        vt100::Color::Default => default,
        vt100::Color::Rgb(r, g, b) => [r, g, b],
        vt100::Color::Idx(i) => {
            let c =
                anstyle_lossy::xterm_to_rgb(anstyle::Ansi256Color(i), anstyle_lossy::palette::VGA);
            [c.0, c.1, c.2]
        }
    }
}

fn rgb_to_rgba(rgb: &[u8]) -> Vec<u8> {
    rgb.as_chunks::<3>()
        .0
        .iter()
        .flat_map(|&[r, g, b]| [r, g, b, u8::MAX])
        .collect()
}

/// A PNG as RGBA8, as the `png` crate reads it.
pub fn decode_png(bytes: &[u8]) -> Option<Picture> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => rgb_to_rgba(&buf),
        _ => return None,
    };
    Some((rgba, (info.width, info.height)))
}

/// An RGBA canvas.
struct Canvas {
    rgba: Vec<u8>,
    size: (u32, u32),
}

impl Canvas {
    fn new(size: (u32, u32)) -> Self {
        Self {
            rgba: [
                DEFAULT_BACKGROUND[0],
                DEFAULT_BACKGROUND[1],
                DEFAULT_BACKGROUND[2],
                u8::MAX,
            ]
            .repeat(size.0 as usize * size.1 as usize),
            size,
        }
    }

    fn set(&mut self, (x, y): (u32, u32), rgba: [u8; 4]) {
        if x < self.size.0 && y < self.size.1 {
            let i = (y as usize * self.size.0 as usize + x as usize) * 4;
            self.rgba[i..i + 4].copy_from_slice(&rgba);
        }
    }

    fn fill(&mut self, (x, y): (u32, u32), (w, h): (u32, u32), rgb: [u8; 3]) {
        for dy in 0..h {
            for dx in 0..w {
                self.set((x + dx, y + dy), [rgb[0], rgb[1], rgb[2], u8::MAX]);
            }
        }
    }

    /// `rgba` of `size`, stretched (nearest) over `target` pixels at
    /// `origin`; a transparent pixel leaves what is under it.
    fn blit(&mut self, origin: (u32, u32), target: (u32, u32), rgba: &[u8], size: (u32, u32)) {
        if size.0 == 0 || size.1 == 0 {
            return;
        }
        for ty in 0..target.1 {
            let sy = (u64::from(ty) * u64::from(size.1) / u64::from(target.1.max(1))) as usize;
            for tx in 0..target.0 {
                let sx = (u64::from(tx) * u64::from(size.0) / u64::from(target.0.max(1))) as usize;
                let i = (sy * size.0 as usize + sx) * 4;
                if let Some(p) = rgba.get(i..i + 4) {
                    if p[3] > 0 {
                        self.set((origin.0 + tx, origin.1 + ty), [p[0], p[1], p[2], u8::MAX]);
                    }
                }
            }
        }
    }
}
