// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The terminal's keys and mouse, as the gestures the viewer knows.
//!
//! The mouse is a window's: the left button drags the globe, the right one
//! tilts (up and down) and turns (left and right) it, the wheel zooms about
//! the pointer. The keys step the same controller: arrows pan, `+` and `-`
//! zoom, Page Up and Page Down (or Shift with the up and down arrows) tilt,
//! `,` and `.` (or Shift with the left and right arrows) turn, `n` puts
//! north up, `m` cycles the status line, `?` and `h` show the help; `q`,
//! Esc and Ctrl-C quit.
//!
//! The keys are one table, [`BINDINGS`]: the mapping reads it and the help
//! is written from it.

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use tuile_viewer::offscreen::Button;

/// A key's pan: this share of the view.
const PAN_SHARE: f64 = 0.1;
/// A key's tilt, radians.
const TILT_STEP: f64 = 5.0 * std::f64::consts::PI / 180.0;
/// A key's turn, radians.
const TURN_STEP: f64 = 10.0 * std::f64::consts::PI / 180.0;
/// A key's zoom, in wheel lines.
const ZOOM_LINES: f64 = 1.0;

/// A cell, 0-based: column, row.
pub type Cell = (u16, u16);

/// What the person did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Gesture {
    Quit,
    Press(Button, Cell),
    Release(Button),
    MoveTo(Cell),
    /// Wheel lines (positive: in), at a cell — or at the centre.
    Wheel(f64, Option<Cell>),
    /// A share of the view, x right and y down.
    Pan(f64, f64),
    Tilt(f64),
    Turn(f64),
    /// A key of the viewer's own table.
    Key(char),
    /// Shows the help, or hides it.
    Help,
    /// The status line: off, compact, full, off…
    Stats,
    /// The terminal is now this many columns and rows.
    Resize(u16, u16),
}

/// Which modifiers a key must carry to be this binding's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mods {
    /// Without Shift (Control and Alt do not matter).
    Plain,
    Shift,
    Ctrl,
    /// Whatever: a character's case and a keyboard's Shift are no business
    /// of the binding.
    Any,
}

/// One key of a binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Key {
    pub(crate) code: KeyCode,
    pub(crate) mods: Mods,
}

impl Key {
    fn matches(&self, event: &KeyEvent) -> bool {
        let shift = event.modifiers.contains(KeyModifiers::SHIFT);
        let ctrl = event.modifiers.contains(KeyModifiers::CONTROL);
        event.code == self.code
            && match self.mods {
                Mods::Plain => !shift,
                Mods::Shift => shift,
                Mods::Ctrl => ctrl,
                Mods::Any => true,
            }
    }
}

const fn ch(c: char) -> Key {
    Key {
        code: KeyCode::Char(c),
        mods: Mods::Any,
    }
}

const fn plain(code: KeyCode) -> Key {
    Key {
        code,
        mods: Mods::Plain,
    }
}

const fn shifted(code: KeyCode) -> Key {
    Key {
        code,
        mods: Mods::Shift,
    }
}

/// A key of the terminal and what it does: the one place a key is mapped.
/// The keys are read from it (`from_key`), and the help (`?`, and `--help`)
/// is written from it, so a key cannot be mapped and missing from the help.
#[derive(Debug)]
pub(crate) struct Binding {
    pub(crate) keys: &'static [Key],
    /// How the help names the keys.
    pub(crate) label: &'static str,
    pub(crate) what: &'static str,
    pub(crate) gesture: Gesture,
}

/// The keys, first match wins: Ctrl-C before the plain letters, Shift with
/// an arrow before the arrow.
pub(crate) const BINDINGS: &[Binding] = &[
    Binding {
        keys: &[ch('?'), ch('h')],
        label: "? h",
        what: "show or hide this help",
        gesture: Gesture::Help,
    },
    Binding {
        keys: &[ch('m'), ch('M')],
        label: "m",
        what: "status line: off, compact, full (every stage's p50 and p95)",
        gesture: Gesture::Stats,
    },
    Binding {
        keys: &[
            plain(KeyCode::Up),
            plain(KeyCode::Down),
            plain(KeyCode::Left),
            plain(KeyCode::Right),
        ],
        label: "arrows",
        what: "move the globe (the ground follows the arrow's opposite)",
        // The four arrows are four gestures: see `arrow`.
        gesture: Gesture::Pan(0.0, 0.0),
    },
    Binding {
        keys: &[
            shifted(KeyCode::Up),
            shifted(KeyCode::Down),
            Key {
                code: KeyCode::PageUp,
                mods: Mods::Any,
            },
            Key {
                code: KeyCode::PageDown,
                mods: Mods::Any,
            },
        ],
        label: "PageUp PageDown, Shift+Up Shift+Down",
        what: "tilt",
        gesture: Gesture::Tilt(0.0),
    },
    Binding {
        keys: &[
            ch(','),
            ch('<'),
            ch('.'),
            ch('>'),
            shifted(KeyCode::Left),
            shifted(KeyCode::Right),
        ],
        label: ", . Shift+Left Shift+Right",
        what: "turn",
        gesture: Gesture::Turn(0.0),
    },
    Binding {
        keys: &[ch('+'), ch('='), ch('-'), ch('_')],
        label: "+ -",
        what: "zoom",
        gesture: Gesture::Wheel(0.0, None),
    },
    Binding {
        keys: &[ch('n'), ch('N')],
        label: "n",
        what: "north up",
        gesture: Gesture::Key('n'),
    },
    Binding {
        keys: &[
            Key {
                code: KeyCode::Char('c'),
                mods: Mods::Ctrl,
            },
            ch('q'),
            plain(KeyCode::Esc),
        ],
        label: "q Esc Ctrl-C",
        what: "quit (Esc first closes the help)",
        gesture: Gesture::Quit,
    },
];

/// A mouse gesture and what it does, for the help.
pub(crate) struct MouseBinding {
    /// What the test sweeps the mapping against.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) kind: MouseEventKind,
    pub(crate) label: &'static str,
    pub(crate) what: &'static str,
}

pub(crate) const MOUSE: &[MouseBinding] = &[
    MouseBinding {
        kind: MouseEventKind::Down(MouseButton::Left),
        label: "left button, drag",
        what: "move the globe",
    },
    MouseBinding {
        kind: MouseEventKind::Down(MouseButton::Right),
        label: "right button, drag",
        what: "tilt (up and down) and turn (left and right)",
    },
    MouseBinding {
        kind: MouseEventKind::ScrollUp,
        label: "wheel",
        what: "zoom about the pointer",
    },
];

/// The gesture an event makes, if any.
pub fn gesture(event: &Event) -> Option<Gesture> {
    match event {
        Event::Key(key) if key.kind != KeyEventKind::Release => from_key(key),
        Event::Mouse(mouse) => from_mouse(mouse),
        Event::Resize(cols, rows) => Some(Gesture::Resize(*cols, *rows)),
        _ => None,
    }
}

/// The binding a key is, if any.
pub(crate) fn binding_of(key: &KeyEvent) -> Option<&'static Binding> {
    BINDINGS
        .iter()
        .find(|binding| binding.keys.iter().any(|k| k.matches(key)))
}

fn from_key(key: &KeyEvent) -> Option<Gesture> {
    let binding = binding_of(key)?;
    // The bindings that stand for several gestures (the four arrows, the
    // two ways to turn) are told apart by the key.
    Some(match (binding.gesture, key.code) {
        (Gesture::Pan(..), KeyCode::Up) => Gesture::Pan(0.0, PAN_SHARE),
        // The ground follows the arrow's opposite: the eye goes where it
        // points.
        (Gesture::Pan(..), KeyCode::Down) => Gesture::Pan(0.0, -PAN_SHARE),
        (Gesture::Pan(..), KeyCode::Left) => Gesture::Pan(PAN_SHARE, 0.0),
        (Gesture::Pan(..), KeyCode::Right) => Gesture::Pan(-PAN_SHARE, 0.0),
        (Gesture::Tilt(..), KeyCode::Up | KeyCode::PageUp) => Gesture::Tilt(TILT_STEP),
        (Gesture::Tilt(..), _) => Gesture::Tilt(-TILT_STEP),
        (Gesture::Turn(..), KeyCode::Char(',' | '<') | KeyCode::Left) => Gesture::Turn(-TURN_STEP),
        (Gesture::Turn(..), _) => Gesture::Turn(TURN_STEP),
        (Gesture::Wheel(..), KeyCode::Char('+' | '=')) => Gesture::Wheel(ZOOM_LINES, None),
        (Gesture::Wheel(..), _) => Gesture::Wheel(-ZOOM_LINES, None),
        (gesture, _) => gesture,
    })
}

/// The keys and mouse as the help lists them: one line each.
pub(crate) fn key_lines() -> Vec<(String, String)> {
    let keys = BINDINGS
        .iter()
        .map(|b| (b.label.to_owned(), b.what.to_owned()));
    let mouse = MOUSE
        .iter()
        .map(|m| (format!("mouse: {}", m.label), m.what.to_owned()));
    keys.chain(mouse).collect()
}

fn from_mouse(mouse: &MouseEvent) -> Option<Gesture> {
    let at = (mouse.column, mouse.row);
    let gesture = match mouse.kind {
        MouseEventKind::Down(button) => Gesture::Press(button_of(button)?, at),
        MouseEventKind::Up(button) => Gesture::Release(button_of(button)?),
        MouseEventKind::Drag(_) | MouseEventKind::Moved => Gesture::MoveTo(at),
        MouseEventKind::ScrollUp => Gesture::Wheel(ZOOM_LINES, Some(at)),
        MouseEventKind::ScrollDown => Gesture::Wheel(-ZOOM_LINES, Some(at)),
        _ => return None,
    };
    Some(gesture)
}

fn button_of(button: MouseButton) -> Option<Button> {
    match button {
        MouseButton::Left => Some(Button::Primary),
        MouseButton::Right => Some(Button::Secondary),
        MouseButton::Middle => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every key the mapping gives a gesture is in the help, under the
    /// label of the binding that gave it; every binding's keys give one.
    /// The sweep is every character of ASCII and every named key the
    /// mapping could use, with every modifier it tells apart.
    #[test]
    fn a_mapped_key_cannot_be_missing_from_the_help() {
        let help: String = key_lines()
            .iter()
            .map(|(label, what)| format!("{label} {what}\n"))
            .collect();
        let mut codes: Vec<KeyCode> = (0u8..128).map(|b| KeyCode::Char(char::from(b))).collect();
        codes.extend([
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::PageUp,
            KeyCode::PageDown,
            KeyCode::Esc,
            KeyCode::Enter,
            KeyCode::Tab,
            KeyCode::Home,
            KeyCode::End,
        ]);
        let mods = [
            KeyModifiers::NONE,
            KeyModifiers::SHIFT,
            KeyModifiers::CONTROL,
            KeyModifiers::SHIFT | KeyModifiers::CONTROL,
        ];
        let mut mapped = 0;
        for code in &codes {
            for modifiers in mods {
                let key = KeyEvent::new(*code, modifiers);
                let event = Event::Key(key);
                match (gesture(&event), binding_of(&key)) {
                    (Some(_), Some(binding)) => {
                        mapped += 1;
                        assert!(help.contains(binding.label), "{code:?} {modifiers:?}");
                        assert!(help.contains(binding.what), "{code:?} {modifiers:?}");
                    }
                    (None, None) => {}
                    other => panic!("{code:?} {modifiers:?}: {other:?}"),
                }
            }
        }
        assert!(mapped > 20, "the sweep found {mapped} mapped keys");
        for binding in BINDINGS {
            for key in binding.keys {
                let mods = match key.mods {
                    Mods::Plain | Mods::Any => KeyModifiers::NONE,
                    Mods::Shift => KeyModifiers::SHIFT,
                    Mods::Ctrl => KeyModifiers::CONTROL,
                };
                let event = KeyEvent::new(key.code, mods);
                assert!(gesture(&Event::Key(event)).is_some(), "{key:?}");
            }
        }
    }

    /// Every mouse gesture the mapping has is in the table the help is
    /// written from.
    #[test]
    fn every_mouse_gesture_is_in_the_help() {
        let at = |kind| {
            from_mouse(&MouseEvent {
                kind,
                column: 0,
                row: 0,
                modifiers: KeyModifiers::NONE,
            })
        };
        for kind in [
            MouseEventKind::Down(MouseButton::Left),
            MouseEventKind::Down(MouseButton::Right),
            MouseEventKind::ScrollUp,
            MouseEventKind::ScrollDown,
        ] {
            assert!(at(kind).is_some());
            let listed = MOUSE.iter().any(|m| {
                std::mem::discriminant(&m.kind) == std::mem::discriminant(&kind)
                    && (!matches!(kind, MouseEventKind::Down(_)) || m.kind == kind)
                    || (matches!(kind, MouseEventKind::ScrollDown)
                        && m.kind == MouseEventKind::ScrollUp)
            });
            assert!(listed, "{kind:?}");
        }
    }

    #[test]
    fn the_keys_do_what_they_did() {
        let key = |code| from_key(&KeyEvent::new(code, KeyModifiers::NONE));
        let shifted = |code| from_key(&KeyEvent::new(code, KeyModifiers::SHIFT));
        assert_eq!(key(KeyCode::Up), Some(Gesture::Pan(0.0, PAN_SHARE)));
        assert_eq!(key(KeyCode::Left), Some(Gesture::Pan(PAN_SHARE, 0.0)));
        assert_eq!(shifted(KeyCode::Up), Some(Gesture::Tilt(TILT_STEP)));
        assert_eq!(shifted(KeyCode::Left), Some(Gesture::Turn(-TURN_STEP)));
        assert_eq!(key(KeyCode::Char('.')), Some(Gesture::Turn(TURN_STEP)));
        assert_eq!(key(KeyCode::Char('-')), Some(Gesture::Wheel(-1.0, None)));
        assert_eq!(key(KeyCode::Char('n')), Some(Gesture::Key('n')));
        assert_eq!(key(KeyCode::Char('?')), Some(Gesture::Help));
        assert_eq!(key(KeyCode::Char('h')), Some(Gesture::Help));
        assert_eq!(key(KeyCode::Char('m')), Some(Gesture::Stats));
        assert_eq!(key(KeyCode::Esc), Some(Gesture::Quit));
        assert_eq!(
            from_key(&KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Some(Gesture::Quit)
        );
    }
}
