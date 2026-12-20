// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The terminal's own flags. Every other flag is the viewer's (the view,
//! the sources, the lighting) and is passed on to it.

use std::path::PathBuf;
use std::time::Duration;

use tuile_viewer::offscreen::AdapterChoice;

use crate::output::{ColourChoice, OutputChoice};

/// The terminal's flags.
#[derive(Debug, Clone)]
pub struct Options {
    pub output: OutputChoice,
    pub colours: ColourChoice,
    pub adapter: AdapterChoice,
    /// Frames a second at most; as fast as the terminal takes them if unset.
    pub max_fps: Option<f64>,
    /// The largest frame sent, pixels; the terminal's own if unset.
    pub max_size: Option<(u32, u32)>,
    /// How long the terminal is given to answer the probe.
    pub patience: Duration,
    /// Where the log goes; nowhere if unset.
    pub log: Option<PathBuf>,
    /// Every frame sent, also written there as a PNG.
    pub dump_frames: Option<PathBuf>,
    pub help: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            output: OutputChoice::Detected,
            colours: ColourChoice::Detected,
            adapter: AdapterChoice::Preferred,
            max_fps: None,
            max_size: None,
            patience: crate::probe::PATIENCE,
            log: None,
            dump_frames: None,
            help: false,
        }
    }
}

/// The configuration file read from the support directory when `--config`
/// names none: the terminal's own, so that the window's `config.tuile` is
/// never read by it.
pub const CONFIG_FILE: &str = "terminal.tuile";

pub const USAGE: &str = "\
The globe in this terminal.

TERMINAL FLAGS:
    --output auto|cells|apc|osc|sixel
                          How frames are sent (default: auto, what the terminal
                          answers it shows). apc: the APC graphics protocol
                          (kitty, Ghostty, WezTerm, Konsole); osc: the OSC 1337
                          inline image (iTerm2, WezTerm); sixel (foot, xterm
                          -ti vt340, mlterm, Windows Terminal); cells:
                          half-block cells, any terminal.
    --colours auto|24bit|256
                          Colours of half-block cells (default: 24-bit when
                          COLORTERM says so).
    --adapter auto|software
                          The GPU, or a software rasterizer where the platform
                          has one (default: auto).
    --max-fps <n>         Frames a second at most (default: as fast as the
                          terminal takes them).
    --max-size <W>x<H>    The largest frame sent, pixels (default: the
                          terminal's text area).
    --probe-ms <n>        How long the terminal is given to answer (default 500).
    --log <file>          The engine's log (default: none).
    --dump-frames <dir>   Every frame sent, also as a PNG.

ACCESS TOKEN, first found wins:
    1. the environment variable the host names for it;
    2. --config <file>: a .tuile file whose table for the host holds
       `token = \"...\"`, read for this session only; a file that cannot be
       read is an error;
    3. terminal.tuile in the application's support directory (on macOS
       ~/Library/Application Support/Tuile/terminal.tuile; elsewhere
       $XDG_CONFIG_HOME/tuile/terminal.tuile), same format; absent is fine.
       The window's config.tuile is not read here;
    4. what the window application stored (its secure storage, or the file
       `token` in the same directory).
    Reading a file writes nothing and changes none of the window's settings;
    the token is never logged or printed.

KEYS:
    mouse: left-drag moves the globe, right-drag tilts and turns, wheel zooms
    arrows pan · + - zoom · PageUp PageDown (Shift+Up/Down) tilt ·
    , . (Shift+Left/Right) turn · n north up · q Esc Ctrl-C quit

The viewer's flags follow (--lon --lat --altitude --heading --pitch,
--terrain-url, --imagery-template, --lighting…):
";

/// Splits the command line into the terminal's flags and the viewer's.
pub fn split(args: &[String]) -> Result<(Options, Vec<String>), String> {
    let mut options = Options::default();
    let mut rest = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match arg.as_str() {
            "--output" => options.output = OutputChoice::named(&value(arg)?)?,
            "--colours" | "--colors" => options.colours = ColourChoice::named(&value(arg)?)?,
            "--adapter" => options.adapter = AdapterChoice::named(&value(arg)?)?,
            "--max-fps" => options.max_fps = Some(number(arg, &value(arg)?)?),
            "--max-size" => options.max_size = Some(size(&value(arg)?)?),
            "--probe-ms" => {
                options.patience = Duration::from_millis(number(arg, &value(arg)?)? as u64)
            }
            "--log" => options.log = Some(value(arg)?.into()),
            "--dump-frames" => options.dump_frames = Some(value(arg)?.into()),
            "-h" | "--help" => options.help = true,
            _ => rest.push(arg.clone()),
        }
    }
    Ok((options, rest))
}

fn number(name: &str, text: &str) -> Result<f64, String> {
    text.parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n > 0.0)
        .ok_or_else(|| format!("{name} takes a positive number, not `{text}`"))
}

fn size(text: &str) -> Result<(u32, u32), String> {
    let (w, h) = text
        .split_once('x')
        .ok_or_else(|| format!("--max-size takes <W>x<H>, not `{text}`"))?;
    match (w.parse(), h.parse()) {
        (Ok(w), Ok(h)) if w > 0 && h > 0 => Ok((w, h)),
        _ => Err(format!("--max-size takes <W>x<H>, not `{text}`")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The terminal reads a file of its own, never the window's, and its help
    /// says where, in the order the token is looked for.
    #[test]
    fn the_help_names_the_configuration_file_and_the_order() {
        assert_eq!(CONFIG_FILE, "terminal.tuile");
        assert!(USAGE.contains(CONFIG_FILE));
        let place = |needle: &str| USAGE.find(needle).expect(needle);
        assert!(place("environment variable") < place("--config <file>"));
        assert!(place("--config <file>") < place(CONFIG_FILE));
        assert!(place(CONFIG_FILE) < place("window application stored"));
        // `--config` is the viewer's flag: it is passed on, not taken here.
        let args: Vec<String> = ["--config", "mine.tuile"].map(String::from).to_vec();
        assert_eq!(split(&args).unwrap().1, args);
    }

    #[test]
    fn the_terminals_flags_are_taken_and_the_rest_passed_on() {
        let args: Vec<String> = ["--output", "sixel", "--lon", "6.8", "--max-size", "640x400"]
            .map(String::from)
            .to_vec();
        let (options, rest) = split(&args).unwrap();
        assert_eq!(options.output, OutputChoice::Sixel);
        assert_eq!(options.max_size, Some((640, 400)));
        assert_eq!(rest, ["--lon", "6.8"]);
    }
}
