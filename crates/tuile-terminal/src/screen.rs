// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The terminal taken over for the picture, and always given back.
//!
//! Taking it over: raw mode, the alternate screen, the cursor hidden, mouse
//! reporting on, line wrap off. Giving it back is the same in reverse, and
//! happens however the session ends: on quit and on error, when the guard
//! is dropped; on a panic, from the panic hook — before the message is
//! printed, so the message lands on the terminal the person had — and again
//! when unwinding drops the guard.

use std::io::Write;
use std::sync::Mutex;

/// What is sent to take the terminal over.
pub const ENTER: &[u8] = b"\x1b[?1049h\x1b[?25l\x1b[?7l\x1b[?1000h\x1b[?1002h\x1b[?1006h";

/// What is sent to give it back: no frame half-applied, every image
/// deleted (the APC graphics protocol keeps them past the alternate screen),
/// colours reset, mouse reporting off, line wrap and the cursor back, the
/// main screen again.
pub const LEAVE: &[u8] = b"\x1b[?2026l\x1b_Ga=d,d=A,q=2\x1b\\\x1b[0m\x1b[?1006l\x1b[?1002l\x1b[?1000l\x1b[?7h\x1b[?25h\x1b[?1049l";

/// The terminal's line discipline: raw or cooked.
pub trait Modes {
    fn set_raw(&mut self, raw: bool) -> std::io::Result<()>;
}

/// The process's own terminal, through crossterm.
pub struct ProcessModes;

impl Modes for ProcessModes {
    fn set_raw(&mut self, raw: bool) -> std::io::Result<()> {
        if raw {
            crossterm::terminal::enable_raw_mode()
        } else {
            crossterm::terminal::disable_raw_mode()
        }
    }
}

/// The terminal, taken over until dropped.
pub struct Guard<W: Write, M: Modes> {
    out: W,
    modes: M,
    held: bool,
}

impl<W: Write, M: Modes> Guard<W, M> {
    /// Takes the terminal over. Given back at once if that fails half way.
    pub fn take(out: W, modes: M) -> std::io::Result<Self> {
        let mut guard = Self {
            out,
            modes,
            held: true,
        };
        guard.modes.set_raw(true)?;
        guard.out.write_all(ENTER)?;
        guard.out.flush()?;
        Ok(guard)
    }

    /// Where frames are written.
    pub fn out(&mut self) -> &mut W {
        &mut self.out
    }

    /// Gives the terminal back; again is nothing.
    pub fn give_back(&mut self) {
        if !std::mem::replace(&mut self.held, false) {
            return;
        }
        // Each step whatever the one before did: a terminal half given back
        // is worse than one given back with an error.
        let _ = self.out.write_all(LEAVE);
        let _ = self.out.flush();
        let _ = self.modes.set_raw(false);
    }
}

impl<W: Write, M: Modes> Drop for Guard<W, M> {
    fn drop(&mut self) {
        self.give_back();
    }
}

/// stderr as it was before the picture went up: put back on the way out.
#[cfg(unix)]
static STDERR: Mutex<Option<std::os::fd::OwnedFd>> = Mutex::new(None);

/// Sends stderr to `to` while the picture is up — a line written there
/// would land in the middle of the picture — keeping where it went.
#[cfg(unix)]
pub fn divert_stderr(to: &std::fs::File) -> std::io::Result<()> {
    let saved = rustix::io::dup(std::io::stderr())?;
    rustix::stdio::dup2_stderr(to)?;
    if let Ok(mut slot) = STDERR.lock() {
        slot.get_or_insert(saved);
    }
    Ok(())
}

/// Puts stderr back where it went before [`divert_stderr`].
pub fn restore_stderr() {
    #[cfg(unix)]
    if let Ok(mut slot) = STDERR.lock() {
        if let Some(saved) = slot.take() {
            let _ = rustix::stdio::dup2_stderr(&saved);
        }
    }
}

/// Gives the terminal back before any panic message is printed, then
/// prints it as the hook before would have.
pub fn give_back_on_panic() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let mut out = std::io::stdout();
        let _ = out.write_all(LEAVE);
        let _ = out.flush();
        let _ = crossterm::terminal::disable_raw_mode();
        restore_stderr();
        before(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Sink(Arc<Mutex<Vec<u8>>>);

    impl Write for Sink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().map_or(Ok(0), |mut v| {
                v.extend_from_slice(buf);
                Ok(buf.len())
            })
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[derive(Clone, Default)]
    struct Raw(Arc<Mutex<bool>>);

    impl Modes for Raw {
        fn set_raw(&mut self, raw: bool) -> std::io::Result<()> {
            if let Ok(mut r) = self.0.lock() {
                *r = raw;
            }
            Ok(())
        }
    }

    /// **A panic in the middle of a frame gives the terminal back**: raw
    /// mode off, and the last bytes written are the ones that leave the
    /// alternate screen, show the cursor and stop the mouse reports.
    #[test]
    fn the_terminal_is_given_back_after_a_panic() {
        let (sink, raw) = (Sink::default(), Raw::default());
        let (s, r) = (sink.clone(), raw.clone());
        let outcome = std::panic::catch_unwind(move || {
            let mut guard = Guard::take(s, r).unwrap_or_else(|_| unreachable!("a sink"));
            let _ = guard.out().write_all(b"\x1b[?2026h\x1b[1;1Hhalf a frame");
            panic!("the engine fell over mid-frame");
        });
        assert!(outcome.is_err());
        assert!(
            !*raw.0.lock().unwrap_or_else(|e| e.into_inner()),
            "raw mode is off"
        );
        let written = sink.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        assert!(written.starts_with(ENTER));
        assert!(written.ends_with(LEAVE), "the way out was written last");
    }

    #[test]
    fn giving_back_twice_writes_the_way_out_once() {
        let (sink, raw) = (Sink::default(), Raw::default());
        let mut guard = Guard::take(sink.clone(), raw).unwrap_or_else(|_| unreachable!("a sink"));
        guard.give_back();
        drop(guard);
        let written = sink.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        assert_eq!(written.len(), ENTER.len() + LEAVE.len());
    }
}
