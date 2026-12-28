// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright lapoule.dev

//! A service's work, heard as it goes: the asker's side of
//! [`crate::progress`].
//!
//! A step that asks a render service for a segment or a film's final stage
//! asks to be answered in lines, and tells whoever waits on it — the engine
//! running the step — that the work is alive on each line that says it moved
//! on, and only on those. An engine with heartbeats of its own (a workflow
//! activity's heartbeat and its timeout) is told through [`Asker::alive`];
//! one without them still has the bounds kept here:
//!
//! - **no progress for [`Bounds::silence`]** ends the try as a stall, worth
//!   another try ([`Unheard::Stalled`]): the request is dropped — the service
//!   stops the work it started — and the engine tries again at once instead
//!   of when the step's deadline comes;
//! - **a wait is not a silence**: a service that says it waits (for the
//!   pack, for its card) is alive, and the wait is bounded apart, by
//!   [`Bounds::waiting`].
//!
//! A line that repeats the last says nothing new, and is not progress.

use std::future::Future;
use std::time::Duration;

use serde::de::DeserializeOwned;
use tokio::time::Instant;
use tuile_film::make::Failed;

use crate::progress::{Line, Report, NDJSON};

/// How long a service may say nothing new, and how long it may wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    pub silence: Duration,
    pub waiting: Duration,
}

/// `request`, asking to be answered in lines.
pub fn in_lines(request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    request.header(reqwest::header::ACCEPT, NDJSON)
}

/// Whoever waits for the work: told it is alive, and gone when it is.
pub trait Asker: Sync {
    /// The work moved on.
    fn alive(&self) -> impl Future<Output = Result<(), String>> + Send;
    /// Resolves once the work is no longer wanted.
    fn gone(&self) -> impl Future<Output = ()> + Send;
}

/// An asker with no heartbeat of its own, never gone: the bounds alone
/// watch the work.
pub struct Alone;

impl Asker for Alone {
    async fn alive(&self) -> Result<(), String> {
        Ok(())
    }

    async fn gone(&self) {
        std::future::pending().await
    }
}

/// Why the work's answer was not heard.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Unheard {
    /// Nothing new said for `after`.
    #[error("the service's work made no progress for {} s (last: {})", .after.as_secs(), said(.last))]
    Stalled { last: Report, after: Duration },
    /// It said it waited for longer than its bound.
    #[error("the service waited for {} s (last: {})", .after.as_secs(), said(.last))]
    WaitedTooLong { last: Report, after: Duration },
    /// The service's own failure, as it said it.
    #[error("the service: {0}")]
    Failed(String),
    /// The work is no longer wanted.
    #[error("no longer wanted")]
    Cancelled,
    /// The answer itself: torn, ended early, unreadable.
    #[error("the service's answer: {0}")]
    Broken(String),
}

impl Unheard {
    /// The try's failure: a stall or a torn answer is worth another try;
    /// the service's own failure is as `failed` reads it.
    pub fn into_failed(self, failed: impl FnOnce(String) -> Failed) -> Failed {
        match self {
            Unheard::Failed(message) => failed(message),
            other => Failed::once(other.to_string()),
        }
    }
}

/// A report as a person reads it.
fn said(r: &Report) -> String {
    let mut said = r.step.name().to_string();
    if r.waiting {
        said.push_str(", waiting");
    }
    if r.of > 0 || r.frames > 0 {
        said.push_str(&format!(
            ", {}/{} frames, {} encoded",
            r.frames, r.of, r.encoded
        ));
    }
    if r.pass > 0 {
        said.push_str(&format!(", pass {}", r.pass));
    }
    if r.bytes > 0 {
        said.push_str(&format!(", {:.1} MB moved", r.bytes as f64 / 1e6));
    }
    said
}

/// The work's answer, read from `response` line by line: `asker` told it
/// is alive at each line that says the work moved on — or waits — and the
/// answer given up once nothing new is said for `bounds.silence`, or a wait
/// goes past `bounds.waiting`. Dropped, the response closes its connection
/// and the service stops the work.
pub async fn listen<T: DeserializeOwned>(
    asker: &impl Asker,
    mut response: reqwest::Response,
    bounds: Bounds,
) -> Result<T, Unheard> {
    let mut last: Option<Report> = None;
    let mut moved = Instant::now();
    let mut waiting_since: Option<Instant> = None;
    let mut pending: Vec<u8> = Vec::new();
    let gone = asker.gone();
    tokio::pin!(gone);
    loop {
        let next = tokio::select! {
            next = tokio::time::timeout_at(moved + bounds.silence, response.chunk()) => next,
            () = &mut gone => return Err(Unheard::Cancelled),
        };
        let bytes = match next {
            Err(_) => {
                return Err(Unheard::Stalled {
                    last: last.unwrap_or_default(),
                    after: moved.elapsed(),
                })
            }
            Ok(Err(e)) => return Err(Unheard::Broken(e.to_string())),
            Ok(Ok(None)) => return Err(Unheard::Broken("it ended before its last line".into())),
            Ok(Ok(Some(bytes))) => bytes,
        };
        pending.extend_from_slice(&bytes);
        while let Some(end) = pending.iter().position(|b| *b == b'\n') {
            let line: Line<T> = serde_json::from_slice(&pending[..end])
                .map_err(|e| Unheard::Broken(format!("a line: {e}")))?;
            pending.drain(..=end);
            let report = match line {
                Line::Done { output } => return Ok(output),
                Line::Failed { failure } => return Err(Unheard::Failed(failure.message)),
                Line::Progress(report) => report,
            };
            if report.waiting {
                let since = *waiting_since.get_or_insert_with(Instant::now);
                if since.elapsed() > bounds.waiting {
                    return Err(Unheard::WaitedTooLong {
                        last: report,
                        after: since.elapsed(),
                    });
                }
            } else {
                waiting_since = None;
            }
            if report.waiting || last != Some(report) {
                moved = Instant::now();
                last = Some(report);
                asker.alive().await.map_err(Unheard::Broken)?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::progress::Step;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tokio::io::AsyncWriteExt;

    struct Counted(AtomicU32);

    impl Asker for Counted {
        async fn alive(&self) -> Result<(), String> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        async fn gone(&self) {
            std::future::pending().await
        }
    }

    fn progress(step: Step, frames: u64, waiting: bool) -> String {
        let line: Line<u32> = Line::Progress(Report {
            step,
            waiting,
            frames,
            of: 100,
            ..Report::default()
        });
        serde_json::to_string(&line).expect("line")
    }

    fn done(output: u32) -> String {
        serde_json::to_string(&Line::Done { output }).expect("line")
    }

    /// A service that writes `(delay in ms, line)` in lines, then holds the
    /// connection open and says nothing more.
    async fn service(lines: Vec<(u64, String)>) -> reqwest::Response {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let at = format!("http://{}", listener.local_addr().expect("addr"));
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("accept");
            let mut asked = [0u8; 1024];
            let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut asked).await;
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: {NDJSON}\r\ntransfer-encoding: chunked\r\n\r\n"
            );
            socket.write_all(head.as_bytes()).await.expect("head");
            for (delay, line) in lines {
                tokio::time::sleep(Duration::from_millis(delay)).await;
                let chunk = format!("{line}\n");
                let framed = format!("{:x}\r\n{chunk}\r\n", chunk.len());
                if socket.write_all(framed.as_bytes()).await.is_err() {
                    return;
                }
            }
            std::future::pending::<()>().await;
        });
        in_lines(reqwest::Client::new().post(&at))
            .send()
            .await
            .expect("answered")
    }

    fn bounds(silence: u64, waiting: u64) -> Bounds {
        Bounds {
            silence: Duration::from_millis(silence),
            waiting: Duration::from_millis(waiting),
        }
    }

    /// **Each line that says the work moved on is a heartbeat**, a repeated
    /// one is not; the last line is the answer.
    #[tokio::test]
    async fn the_work_is_alive_on_each_new_line_and_answers_at_the_last() {
        let response = service(vec![
            (0, progress(Step::Render, 1, false)),
            (10, progress(Step::Render, 1, false)),
            (10, progress(Step::Render, 2, false)),
            (10, done(42)),
        ])
        .await;
        let asker = Counted(AtomicU32::new(0));
        let answer: u32 = listen(&asker, response, bounds(2000, 2000))
            .await
            .expect("answer");
        assert_eq!(answer, 42);
        assert_eq!(
            asker.0.load(Ordering::SeqCst),
            2,
            "the repeated line is no heartbeat"
        );
    }

    /// **A service that stops moving ends the try as a stall**, worth
    /// another try; one that keeps repeating itself is just as stuck.
    #[tokio::test]
    async fn a_service_that_stops_moving_is_a_stall_worth_another_try() {
        let response = service(vec![
            (0, progress(Step::Render, 1, false)),
            (50, progress(Step::Render, 1, false)),
            (50, progress(Step::Render, 1, false)),
            (50, progress(Step::Render, 1, false)),
        ])
        .await;
        let ended = listen::<u32>(&Alone, response, bounds(120, 2000)).await;
        let Err(Unheard::Stalled { last, .. }) = ended.clone() else {
            panic!("a stall: {ended:?}");
        };
        assert_eq!(last.frames, 1);
        let failed = ended.expect_err("stall").into_failed(Failed::for_good);
        assert_eq!(failed.retry, tuile_film::make::Retry::Same);
        assert!(failed.why.contains("no progress"), "{}", failed.why);
    }

    /// **A wait is not a silence**, but it is bounded apart.
    #[tokio::test]
    async fn a_wait_is_alive_and_bounded_apart() {
        let waits: Vec<(u64, String)> = (0..4)
            .map(|_| (60, progress(Step::CardWait, 0, true)))
            .collect();
        let mut answered = waits.clone();
        answered.push((10, done(7)));
        // Each wait line comes after a longer silence than allowed: alive.
        let answer: u32 = listen(&Alone, service(answered).await, bounds(100, 1000))
            .await
            .expect("a wait is alive");
        assert_eq!(answer, 7);
        // Past its own bound, the wait ends the try.
        let ended = listen::<u32>(&Alone, service(waits).await, bounds(100, 150)).await;
        assert!(
            matches!(ended, Err(Unheard::WaitedTooLong { .. })),
            "{ended:?}"
        );
    }

    /// The service's own failure is as the caller reads it.
    #[tokio::test]
    async fn the_service_s_own_failure_is_read_by_the_caller() {
        let failed = r#"{"line":"failed","failure":{"message":"tiles the store lacks"}}"#;
        let response = service(vec![(0, failed.to_string())]).await;
        let ended = listen::<u32>(&Alone, response, bounds(2000, 2000)).await;
        assert_eq!(ended, Err(Unheard::Failed("tiles the store lacks".into())));
        let failed = ended.expect_err("failed").into_failed(Failed::for_good);
        assert_eq!(failed.retry, tuile_film::make::Retry::Never);
    }
}
