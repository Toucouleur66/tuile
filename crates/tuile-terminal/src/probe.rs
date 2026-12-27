// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What the terminal can show, asked of the terminal itself.
//!
//! Five questions go out at once, in raw mode, and the answers are read
//! until the last one arrives or the patience runs out:
//!
//! - an APC graphics query (`a=q`): a terminal that has the protocol answers
//!   `OK` for image 31;
//! - `CSI 14 t` and `CSI 16 t`: the text area and a cell, in pixels;
//! - `CSI > q` (XTVERSION): the terminal's name and version;
//! - `CSI c` (primary device attributes), last, because nearly every
//!   terminal answers it: its parameters say sixel (`4`) and the
//!   clipboard (`52`), and its arrival
//!   says every answer that was coming has come.
//!
//! A terminal that answers nothing — or a pipe, or a multiplexer that eats
//! the questions — leaves every answer empty, and the choice falls back to
//! half-block cells.
//!
//! Written here rather than through `ratatui-image`'s picker, which asks the
//! same questions: its reader is a thread blocked on stdin that outlives a
//! terminal which never answers, and then takes the first keys typed.
//! Here stdin is polled with a deadline and read unbuffered, so nothing
//! past the answers is consumed.

use std::time::{Duration, Instant};

use crate::output::{ColourChoice, Colours, Output, OutputChoice};

/// The questions, in the order they are answered.
pub const QUERY: &[u8] = b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[14t\x1b[16t\x1b[>q\x1b[c";

/// The APC graphics answer for the query's image.
const GRAPHICS_OK: &[u8] = b"\x1b_Gi=31;OK";

/// The primary device attribute that says sixel.
const SIXEL_ATTRIBUTE: u16 = 4;

/// The one that says the clipboard can be written (OSC 52).
const CLIPBOARD_ATTRIBUTE: u16 = 52;

/// `CSI 14 t` and `CSI 16 t`'s answers lead with these.
const TEXT_AREA_REPORT: u16 = 4;
const CELL_REPORT: u16 = 6;

/// How long the terminal is given to answer, unless the command line says.
pub const PATIENCE: Duration = Duration::from_millis(500);

/// What the terminal said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Answers {
    /// It shows images by the APC graphics protocol.
    pub graphics: bool,
    /// Its device attributes include sixel.
    pub sixel: bool,
    /// Its device attributes include writing to the clipboard.
    pub clipboard: bool,
    /// It answered the device attributes: every answer is in.
    pub attributes: bool,
    /// Its text area, pixels across and down.
    pub text_area: Option<(u32, u32)>,
    /// A cell, pixels across and down.
    pub cell: Option<(u32, u32)>,
    /// Its name and version, as XTVERSION says them.
    pub version: Option<String>,
}

/// Reads every answer in `bytes`.
pub fn parse(bytes: &[u8]) -> Answers {
    let mut reader = Reader::default();
    let mut parser = vte::Parser::new();
    parser.advance(&mut reader, bytes);
    reader.answers.graphics = contains(bytes, GRAPHICS_OK);
    reader.answers
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

#[derive(Default)]
struct Reader {
    answers: Answers,
    /// XTVERSION's text, between its `DCS > |` and the string terminator.
    version: Option<Vec<u8>>,
}

impl vte::Perform for Reader {
    fn csi_dispatch(
        &mut self,
        params: &vte::Params,
        intermediates: &[u8],
        _ignore: bool,
        action: char,
    ) {
        let values: Vec<u16> = params.iter().flat_map(|p| p.iter().copied()).collect();
        match (action, intermediates) {
            ('c', [b'?']) => {
                self.answers.attributes = true;
                let has = |attribute| values.iter().skip(1).any(|v| *v == attribute);
                self.answers.sixel = has(SIXEL_ATTRIBUTE);
                self.answers.clipboard = has(CLIPBOARD_ATTRIBUTE);
            }
            ('t', []) => {
                if let [kind, height, width] = values[..] {
                    let size = Some((u32::from(width), u32::from(height)));
                    match kind {
                        TEXT_AREA_REPORT => self.answers.text_area = size,
                        CELL_REPORT => self.answers.cell = size,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }

    fn hook(&mut self, _params: &vte::Params, intermediates: &[u8], _ignore: bool, action: char) {
        if intermediates == b">" && action == '|' {
            self.version = Some(Vec::new());
        }
    }

    fn put(&mut self, byte: u8) {
        if let Some(text) = self.version.as_mut() {
            text.push(byte);
        }
    }

    fn unhook(&mut self) {
        if let Some(text) = self.version.take() {
            self.answers.version = Some(String::from_utf8_lossy(&text).into_owned());
        }
    }
}

/// Where the questions go and the answers come from.
pub trait Tty {
    fn send(&mut self, bytes: &[u8]) -> std::io::Result<()>;
    /// What arrives within `within`: 0 bytes when nothing did.
    fn receive(&mut self, buf: &mut [u8], within: Duration) -> std::io::Result<usize>;
}

/// Asks the questions and waits, at most `patience`, for the answers.
/// A terminal that cannot be read is one that answered nothing.
pub fn ask(tty: &mut impl Tty, patience: Duration) -> Answers {
    if tty.send(QUERY).is_err() {
        return Answers::default();
    }
    let deadline = Instant::now() + patience;
    let mut heard = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match tty.receive(&mut buf, left) {
            Ok(0) | Err(_) => break,
            Ok(n) => heard.extend_from_slice(&buf[..n]),
        }
        if parse(&heard).attributes {
            break;
        }
    }
    parse(&heard)
}

/// What the environment says of the terminal, beside its answers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hints {
    /// `COLORTERM`.
    pub colorterm: Option<String>,
    /// `TERM_PROGRAM`.
    pub term_program: Option<String>,
}

impl Hints {
    pub fn from_environment() -> Self {
        Self {
            colorterm: std::env::var("COLORTERM").ok(),
            term_program: std::env::var("TERM_PROGRAM").ok(),
        }
    }
}

/// Terminals known to show the OSC 1337 inline-image protocol, by the name
/// they give: iTerm2 and WezTerm (help text names them; nothing else does).
const INLINE_IMAGE_TERMINALS: [&str; 3] = ["iTerm2", "iTerm.app", "WezTerm"];

/// The output for what the terminal said, unless the command line forces
/// one: the APC graphics protocol, else the OSC inline image, else sixel,
/// else half-block cells.
pub fn choose(
    answers: &Answers,
    hints: &Hints,
    output: OutputChoice,
    colours: ColourChoice,
) -> Output {
    let cells = Output::HalfBlocks(colours_of(answers, hints, colours));
    match output {
        OutputChoice::Cells => cells,
        OutputChoice::Apc => Output::ApcGraphics,
        OutputChoice::Osc => Output::OscInlineImage,
        OutputChoice::Sixel => Output::Sixel,
        OutputChoice::Detected if answers.graphics => Output::ApcGraphics,
        OutputChoice::Detected if shows_inline_images(answers, hints) => Output::OscInlineImage,
        OutputChoice::Detected if answers.sixel => Output::Sixel,
        OutputChoice::Detected => cells,
    }
}

fn shows_inline_images(answers: &Answers, hints: &Hints) -> bool {
    let named = |name: &str| INLINE_IMAGE_TERMINALS.iter().any(|t| name.contains(t));
    answers.version.as_deref().is_some_and(named)
        || hints.term_program.as_deref().is_some_and(named)
}

/// 24-bit where the terminal says so, or where it showed it is a graphics
/// terminal; the 256-colour palette otherwise.
fn colours_of(answers: &Answers, hints: &Hints, colours: ColourChoice) -> Colours {
    if let ColourChoice::Exactly(colours) = colours {
        return colours;
    }
    let said = hints
        .colorterm
        .as_deref()
        .is_some_and(|c| c == "truecolor" || c == "24bit");
    if said || answers.graphics || shows_inline_images(answers, hints) {
        Colours::True
    } else {
        Colours::Palette256
    }
}

/// The terminal on this process's stdin and stdout.
#[cfg(unix)]
pub struct Stdio;

#[cfg(unix)]
impl Tty for Stdio {
    fn send(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        use std::io::Write as _;
        let mut out = std::io::stdout().lock();
        out.write_all(bytes)?;
        out.flush()
    }

    fn receive(&mut self, buf: &mut [u8], within: Duration) -> std::io::Result<usize> {
        use rustix::event::{poll, PollFd, PollFlags, Timespec};
        let stdin = std::io::stdin();
        let mut fds = [PollFd::new(&stdin, PollFlags::IN)];
        let timeout = Timespec::try_from(within).map_err(std::io::Error::other)?;
        if poll(&mut fds, Some(&timeout))? == 0 {
            return Ok(0);
        }
        if !fds[0].revents().contains(PollFlags::IN) {
            // Closed or not pollable: nothing will be answered.
            return Ok(0);
        }
        // Unbuffered: what is past the answers stays for the key reader.
        Ok(rustix::io::read(&stdin, buf)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A terminal that hears the questions and says nothing.
    struct Silent {
        sent: Vec<u8>,
    }

    impl Tty for Silent {
        fn send(&mut self, bytes: &[u8]) -> std::io::Result<()> {
            self.sent.extend_from_slice(bytes);
            Ok(())
        }
        fn receive(&mut self, _buf: &mut [u8], within: Duration) -> std::io::Result<usize> {
            std::thread::sleep(within);
            Ok(0)
        }
    }

    /// A terminal that answers with `answer`, once.
    struct Answering(Option<Vec<u8>>);

    impl Tty for Answering {
        fn send(&mut self, _bytes: &[u8]) -> std::io::Result<()> {
            Ok(())
        }
        fn receive(&mut self, buf: &mut [u8], _within: Duration) -> std::io::Result<usize> {
            let Some(answer) = self.0.take() else {
                return Ok(0);
            };
            buf[..answer.len()].copy_from_slice(&answer);
            Ok(answer.len())
        }
    }

    /// **A terminal that answers nothing gets half-block cells**, in the
    /// palette it can be trusted with, within the patience given.
    #[test]
    fn a_terminal_that_answers_nothing_falls_back_to_cells() {
        let mut tty = Silent { sent: Vec::new() };
        let began = Instant::now();
        let answers = ask(&mut tty, Duration::from_millis(50));
        assert!(began.elapsed() < Duration::from_secs(2));
        assert_eq!(tty.sent, QUERY, "the questions were asked");
        assert_eq!(answers, Answers::default());
        let output = choose(
            &answers,
            &Hints::default(),
            OutputChoice::Detected,
            ColourChoice::Detected,
        );
        assert_eq!(output, Output::HalfBlocks(Colours::Palette256));
    }

    #[test]
    fn a_graphics_terminal_is_sent_apc_graphics_and_its_pixels_are_read() {
        let mut tty = Answering(Some(
            b"\x1b_Gi=31;OK\x1b\\\x1b[4;820;1000t\x1b[6;20;10t\x1bP>|kitty(0.40)\x1b\\\x1b[?62;22c"
                .to_vec(),
        ));
        let answers = ask(&mut tty, Duration::from_secs(1));
        assert!(answers.graphics && answers.attributes && !answers.sixel);
        assert_eq!(answers.text_area, Some((1000, 820)));
        assert_eq!(answers.cell, Some((10, 20)));
        assert_eq!(answers.version.as_deref(), Some("kitty(0.40)"));
        let output = choose(
            &answers,
            &Hints::default(),
            OutputChoice::Detected,
            ColourChoice::Detected,
        );
        assert_eq!(output, Output::ApcGraphics);
    }

    #[test]
    fn sixel_is_read_from_the_device_attributes() {
        let answers = parse(b"\x1b[?62;4;22c");
        assert!(answers.sixel);
        let output = choose(
            &answers,
            &Hints::default(),
            OutputChoice::Detected,
            ColourChoice::Detected,
        );
        assert_eq!(output, Output::Sixel);
    }
}
