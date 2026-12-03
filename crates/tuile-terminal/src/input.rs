// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The terminal's keys and mouse, as the gestures the viewer knows.
//!
//! The mouse is a window's: the left button drags the globe, the right one
//! tilts (up and down) and turns (left and right) it, the wheel zooms about
//! the pointer. The keys step the same controller: arrows pan, `+` and `-`
//! zoom, Page Up and Page Down (or Shift with the up and down arrows) tilt,
//! `,` and `.` (or Shift with the left and right arrows) turn, `n` puts
//! north up; `q`, Esc and Ctrl-C quit.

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
    /// The terminal is now this many columns and rows.
    Resize(u16, u16),
}

/// The gesture an event makes, if any.
pub fn gesture(event: &Event) -> Option<Gesture> {
    match event {
        Event::Key(key) if key.kind != KeyEventKind::Release => from_key(key),
        Event::Mouse(mouse) => from_mouse(mouse),
        Event::Resize(cols, rows) => Some(Gesture::Resize(*cols, *rows)),
        _ => None,
    }
}

fn from_key(key: &KeyEvent) -> Option<Gesture> {
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    let gesture = match key.code {
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => Gesture::Quit,
        KeyCode::Char('q') | KeyCode::Esc => Gesture::Quit,
        KeyCode::Up if shift => Gesture::Tilt(TILT_STEP),
        KeyCode::Down if shift => Gesture::Tilt(-TILT_STEP),
        KeyCode::Left if shift => Gesture::Turn(-TURN_STEP),
        KeyCode::Right if shift => Gesture::Turn(TURN_STEP),
        // The ground follows the arrow's opposite: the eye goes where it
        // points.
        KeyCode::Up => Gesture::Pan(0.0, PAN_SHARE),
        KeyCode::Down => Gesture::Pan(0.0, -PAN_SHARE),
        KeyCode::Left => Gesture::Pan(PAN_SHARE, 0.0),
        KeyCode::Right => Gesture::Pan(-PAN_SHARE, 0.0),
        KeyCode::PageUp => Gesture::Tilt(TILT_STEP),
        KeyCode::PageDown => Gesture::Tilt(-TILT_STEP),
        KeyCode::Char(',' | '<') => Gesture::Turn(-TURN_STEP),
        KeyCode::Char('.' | '>') => Gesture::Turn(TURN_STEP),
        KeyCode::Char('+' | '=') => Gesture::Wheel(ZOOM_LINES, None),
        KeyCode::Char('-' | '_') => Gesture::Wheel(-ZOOM_LINES, None),
        KeyCode::Char(c @ ('n' | 'N')) => Gesture::Key(c),
        _ => return None,
    };
    Some(gesture)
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
