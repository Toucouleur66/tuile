// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The terminal's own flags. Every other flag is the viewer's (the view,
//! the sources, the lighting) and is passed on to it.

use std::path::PathBuf;
use std::time::Duration;

use tuile_viewer::offscreen::AdapterChoice;

use crate::chrome::StatsMode;
use crate::output::{ColourChoice, OutputChoice};

/// Frames on their way from the GPU, unless `--readback-depth` says: one
/// being copied, one being read, one being drawn.
pub const DEFAULT_READBACK_DEPTH: usize = 3;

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
    /// Frames on their way from the GPU at once, at any size the picture
    /// comes to: the frame being drawn is read back while the next is drawn.
    pub readback_depth: usize,
    /// How long the terminal is given to answer the probe.
    pub patience: Duration,
    /// Where the log goes; nowhere if unset.
    pub log: Option<PathBuf>,
    /// Every frame sent, also written there as a PNG.
    pub dump_frames: Option<PathBuf>,
    /// Where the x key saves the engine's frame; None: the window's own
    /// snapshots folder.
    pub captures: Option<PathBuf>,
    /// The status line at the start: off, compact or full.
    pub stats: StatsMode,
    /// The `tuile://` links on the command line, in order: actions carried
    /// out once the session is up, as the window carries out a link opened.
    pub links: Vec<String>,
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
            readback_depth: DEFAULT_READBACK_DEPTH,
            patience: crate::probe::PATIENCE,
            log: None,
            dump_frames: None,
            captures: None,
            stats: StatsMode::Compact,
            links: Vec::new(),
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
    --readback-depth <n>  Frames on their way from the GPU at once (default 3):
                          the next is drawn while the last is read back.
    --probe-ms <n>        How long the terminal is given to answer (default 500).
    --stats off|compact|full
                          The status line at the start (default: compact); the
                          m key cycles it. Full adds every stage's p50 and p95.
    --log <file>          The engine's log (default: none).
    --dump-frames <dir>   Every frame sent, also as a PNG.
    --captures <dir>      Where the x key saves the engine's frame as a PNG, at its
                          full size (default: Pictures/Tuile, as the window's
                          snapshots).

LINKS:
    Any argument that is a tuile:// link (the one the window's \"view url\"
    gives, e.g. 'tuile://goto?lon=9.085&lat=58.507&altitude=3754.86') is an
    action carried out, in order, once the session is up, exactly as the
    window carries out a link it opens. A link wins over the flags
    (--lon, --lat…) it overlaps. A link the terminal cannot do is refused
    by name and nothing starts. When the session ends, the link to the last
    view is printed on the terminal, to start from it again.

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

{KEYS}
The viewer's flags follow (--lon --lat --altitude --heading --pitch,
--terrain-url, --imagery-template, --lighting, --sea…):
";

/// The usage text: [`USAGE`] with its KEYS section written from the table
/// the keys are mapped by, so the two cannot differ.
pub fn usage() -> String {
    let keys = crate::input::key_lines();
    let width = keys.iter().map(|(label, _)| label.chars().count()).max();
    let mut section = String::from("KEYS (the same list as the ? key shows):\n");
    for (label, what) in keys {
        section += &format!("    {label:<w$}  {what}\n", w = width.unwrap_or(0));
    }
    USAGE.replace("{KEYS}", &section)
}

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
            "--readback-depth" => options.readback_depth = number(arg, &value(arg)?)? as usize,
            "--probe-ms" => {
                options.patience = Duration::from_millis(number(arg, &value(arg)?)? as u64)
            }
            "--stats" => options.stats = StatsMode::named(&value(arg)?)?,
            "--log" => options.log = Some(value(arg)?.into()),
            "--dump-frames" => options.dump_frames = Some(value(arg)?.into()),
            "--captures" => options.captures = Some(value(arg)?.into()),
            "-h" | "--help" => options.help = true,
            link if is_link(link) => options.links.push(arg.clone()),
            _ => rest.push(arg.clone()),
        }
    }
    Ok((options, rest))
}

/// Whether an argument is a steering link: `tuile:` and then whatever the
/// link says, which the viewer reads.
fn is_link(arg: &str) -> bool {
    arg.get(..LINK_SCHEME.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(LINK_SCHEME))
}

const LINK_SCHEME: &str = "tuile:";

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
    fn links_are_taken_in_order_and_flags_still_pass_on() {
        let args: Vec<String> = [
            "--lon",
            "6.8",
            "tuile://goto?lat=1",
            "TUILE://north",
            "--stats",
            "full",
        ]
        .map(String::from)
        .to_vec();
        let (options, rest) = split(&args).unwrap();
        assert_eq!(options.links, ["tuile://goto?lat=1", "TUILE://north"]);
        assert_eq!(rest, ["--lon", "6.8"]);
        assert_eq!(options.stats, StatsMode::Full);
    }

    /// The depth defaults, is stated, and is never zero.
    #[test]
    fn the_readback_depth_is_stated_or_defaulted_and_never_zero() {
        let depth = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
            split(&args).unwrap().0.readback_depth
        };
        assert_eq!(depth(&[]), DEFAULT_READBACK_DEPTH);
        assert_eq!(depth(&["--readback-depth", "5"]), 5);
        let zero: Vec<String> = ["--readback-depth", "0"].map(String::from).to_vec();
        assert!(split(&zero).is_err(), "zero frames in flight is refused");
    }

    /// One table: every key the mapping has is in the usage's KEYS section.
    #[test]
    fn the_usage_lists_every_key() {
        let text = usage();
        assert!(!text.contains("{KEYS}"));
        for (label, what) in crate::input::key_lines() {
            assert!(text.contains(&label) && text.contains(&what), "{label}");
        }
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
