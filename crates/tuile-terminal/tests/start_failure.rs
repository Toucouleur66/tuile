// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A start that fails leaves its reason on the restored main screen.
//!
//! This file is also the terminal over a host that cannot start (it starts
//! itself again); that runs here under a pseudo-terminal, and what it wrote is read back
//! through an emulator, as a person would see it.

use std::io::Read as _;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, PtySize};
use tuile_viewer::{Identity, ImageryChoice, Sources, TerrainChoice, ViewerHost};

const REASON: &str = "the reason that must be readable";

/// A host whose start always fails, with `REASON`.
struct Failing;

#[async_trait::async_trait]
impl ViewerHost for Failing {
    fn identity(&self) -> Identity {
        Identity {
            store: "terminal-failing-start".to_owned(),
            ..Identity::default()
        }
    }

    fn terrain(&self) -> TerrainChoice {
        TerrainChoice {
            asset: 1,
            cache: "failing-start".into(),
        }
    }

    fn imagery(&self) -> Vec<ImageryChoice> {
        vec![ImageryChoice::new("plain", "Plain", 1, "none")]
    }

    async fn connect(&self) -> Result<Arc<dyn Sources>, String> {
        Err(REASON.to_owned())
    }
}

/// Run as the child of itself it is the terminal over [`Failing`]; run by
/// `cargo test` or nextest, it lists and runs the proof.
fn main() {
    if std::env::var_os("TUILE_FAILING_START_CHILD").is_some() {
        tuile_terminal::main(Failing)
    }
    let args = libtest_mimic::Arguments::from_args();
    let trials = vec![libtest_mimic::Trial::test(
        "a_start_that_fails_leaves_its_reason_on_the_main_screen",
        || {
            a_start_that_fails_leaves_its_reason_on_the_main_screen();
            Ok(())
        },
    )];
    libtest_mimic::run(&args, trials).exit()
}

fn a_start_that_fails_leaves_its_reason_on_the_main_screen() {
    let dir = tempfile::tempdir().expect("a directory");
    let log = dir.path().join("log.txt");
    let pair = portable_pty::native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 100,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("a pseudo-terminal");
    let mut command = CommandBuilder::new(std::env::current_exe().expect("this test's path"));
    command.env("TERM", "xterm-256color");
    command.env("TUILE_FAILING_START_CHILD", "1");
    // The terminal answers nothing: the cells fallback, soon.
    command.args(["--output", "cells", "--probe-ms", "50", "--log"]);
    command.arg(&log);
    let mut child = pair.slave.spawn_command(command).expect("the child");
    drop(pair.slave);
    let heard = Arc::new(Mutex::new(Vec::new()));
    let mut reader = pair.master.try_clone_reader().expect("a reader");
    let into = Arc::clone(&heard);
    let reading = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            into.lock().expect("bytes").extend_from_slice(&buf[..n]);
        }
    });
    let began = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("the child") {
            break status;
        }
        assert!(
            began.elapsed() < Duration::from_secs(120),
            "the child did not end"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    drop(pair.master);
    let _ = reading.join();

    assert!(!status.success(), "a failed start exits non-zero");
    let heard = heard.lock().expect("bytes").clone();
    let rows = std::num::NonZeroU16::new(24).expect("rows");
    let cols = std::num::NonZeroU16::new(100).expect("cols");
    let mut screen = vt100::Parser::new(rows, cols, 0);
    screen.process(&heard);
    let shown = screen.screen().contents();
    assert!(
        !screen.screen().alternate_screen(),
        "the alternate screen is left"
    );
    assert!(!screen.screen().hide_cursor(), "the cursor is back");
    assert!(
        shown.contains("Error:") && shown.contains(REASON),
        "the reason is on the main screen, not only in the log; the screen shows:\n{shown}"
    );
}
