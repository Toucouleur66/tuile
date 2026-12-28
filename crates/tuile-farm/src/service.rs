// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright lapoule.dev

//! A render service, asked: the step's side of a long-lived service that
//! keeps its cards set up from one segment to the next, several segments to
//! a card.
//!
//! A segment or a film's final stage is asked of the service in lines
//! ([`crate::listen`]), the asks of a full service spaced and bounded inside
//! the try ([`crate::saturation`]); the service's answer, whole or as its
//! last line, is the step's.
//!
//! **Warm-ups are bounded per film.** A film wakes its service as its bakes
//! near their end, so that the cards are set up when the segments come; one
//! instance takes `renders_per_card` segments at once, so a film of `chunks`
//! wakes [`warm_ups_needed`] instances, and its later warm-ups wake nothing.
//! A warm-up that fails says so and is not a failure: the segment starts the
//! instance itself.

use std::sync::Arc;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::Serialize;
use tuile_film::make::Failed;

use crate::jobs::TokenSource;
use crate::listen::{self, Asker, Bounds};
use crate::progress::NDJSON;
use crate::saturation::{self, Answered, Backoff, Unserved};

/// The warm-ups a film of `chunks` needs: one per instance its segments
/// fill at once, `renders_per_card` to an instance (at least one).
pub fn warm_ups_needed(chunks: u32, renders_per_card: u32) -> u32 {
    chunks.div_ceil(renders_per_card.max(1))
}

/// Which of a film's warm-ups this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WarmUp {
    /// The film's chunks.
    pub chunks: u32,
    /// From 0, in the order the film sends them.
    pub nth: u32,
}

impl WarmUp {
    /// Whether it wakes the service, instances taking `renders_per_card`
    /// segments each: the film's first few only.
    pub fn wakes(self, renders_per_card: u32) -> bool {
        self.nth < warm_ups_needed(self.chunks, renders_per_card)
    }
}

/// Where a render service is, and how it is asked.
#[derive(Clone)]
pub struct RenderService {
    pub client: reqwest::Client,
    /// Its address, without a trailing `/`.
    pub url: String,
    /// What it is called in what is said of it.
    pub name: String,
    /// Segments one instance takes at once: what bounds a film's warm-ups.
    pub renders_per_card: u32,
    /// How the asks of a full service are spaced and bounded.
    pub backoff: Backoff,
    /// How long the service may say nothing new, and wait.
    pub bounds: Bounds,
    /// How long a warm-up waits for a cold instance.
    pub warm_within: Duration,
    /// A bearer token, when the service asks for one.
    pub token: Option<Arc<dyn TokenSource>>,
}

/// What the service answered, before its lines are read.
enum Answer {
    Lines(reqwest::Response),
    Whole(u16, String),
}

impl Answered for Answer {
    fn full(&self) -> Option<String> {
        match self {
            Answer::Lines(_) => None,
            Answer::Whole(status, body) => (*status, body.clone()).full(),
        }
    }
}

impl RenderService {
    /// Wakes the service for `warm`, when it is one of the film's first;
    /// what it did, said. Never a failure.
    pub async fn warm(&self, warm: WarmUp) -> String {
        if !warm.wakes(self.renders_per_card) {
            return format!(
                "{} not warmed: the film's earlier warm-ups woke the instances its segments fill ({} a card)",
                self.name, self.renders_per_card
            );
        }
        let began = tokio::time::Instant::now();
        let asked = async {
            let request = self
                .authorized(self.client.get(format!("{}/", self.url)))
                .await?;
            let response = request.send().await.map_err(|e| e.to_string())?;
            match response.status().is_success() {
                true => Ok(()),
                false => Err(format!("{}", response.status())),
            }
        };
        match tokio::time::timeout(self.warm_within, asked).await {
            Ok(Ok(())) => format!(
                "{} warmed in {:.0} s",
                self.name,
                began.elapsed().as_secs_f64()
            ),
            Ok(Err(e)) => format!("{} not warmed ({e}): the segment starts it", self.name),
            Err(_) => format!(
                "{} not warmed within {} s: the segment starts it",
                self.name,
                self.warm_within.as_secs()
            ),
        }
    }

    /// Asks the service `path` with `order`, in lines, telling `asker` the
    /// work is alive as it moves on: its answer, or the try's failure — a
    /// full service past its bound for good, a stall or a torn answer worth
    /// another try, the service's own failure as `failed` reads it.
    pub async fn ask<T: DeserializeOwned>(
        &self,
        path: &str,
        order: &impl Serialize,
        asker: &impl Asker,
        failed: impl FnOnce(String) -> Failed,
    ) -> Result<T, Failed> {
        let url = format!("{}{path}", self.url);
        let body = serde_json::to_vec(order)
            .map_err(|e| Failed::for_good(format!("the order for {}: {e}", self.name)))?;
        let answer = saturation::ask_until_served(self.backoff, &self.name, || async {
            let request = self
                .authorized(listen::in_lines(self.client.post(&url)))
                .await?
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body.clone());
            let response = request.send().await.map_err(|e| e.to_string())?;
            let lines = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|kind| kind.starts_with(NDJSON));
            if response.status().is_success() && lines {
                return Ok::<_, String>(Answer::Lines(response));
            }
            let status = response.status().as_u16();
            Ok(Answer::Whole(
                status,
                response.text().await.map_err(|e| e.to_string())?,
            ))
        })
        .await;
        match answer {
            Ok(Answer::Lines(response)) => listen::listen(asker, response, self.bounds)
                .await
                .map_err(|unheard| unheard.into_failed(failed)),
            Ok(Answer::Whole(status, body)) if (200..300).contains(&status) => {
                serde_json::from_str(&body)
                    .map_err(|e| Failed::once(format!("{}'s answer: {e}", self.name)))
            }
            Ok(Answer::Whole(status, body)) => Err(failed(format!("{status}: {}", body.trim()))),
            Err(Unserved::Saturated(saturated)) => Err(saturated.into()),
            Err(Unserved::Ask(e)) => Err(Failed::once(format!("{}: {e}", self.name))),
        }
    }

    async fn authorized(
        &self,
        request: reqwest::RequestBuilder,
    ) -> Result<reqwest::RequestBuilder, String> {
        match &self.token {
            Some(token) => {
                let token = token.token(false).await.map_err(|e| e.to_string())?;
                Ok(request.bearer_auth(token))
            }
            None => Ok(request),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listen::Alone;
    use crate::progress::{Line, Report, Step};
    use std::sync::atomic::{AtomicU32, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tuile_film::make::Retry;

    #[test]
    fn a_film_wakes_one_instance_per_card_its_segments_fill() {
        assert_eq!(warm_ups_needed(7, 4), 2);
        assert_eq!(warm_ups_needed(8, 4), 2);
        assert_eq!(warm_ups_needed(9, 4), 3);
        assert_eq!(warm_ups_needed(1, 4), 1);
        assert_eq!(warm_ups_needed(7, 1), 7, "a card a segment: every chunk");
        assert_eq!(warm_ups_needed(7, 0), 7, "never divided by nothing");
        let woken: Vec<bool> = (0..7)
            .map(|nth| WarmUp { chunks: 7, nth }.wakes(4))
            .collect();
        assert_eq!(woken, [true, true, false, false, false, false, false]);
    }

    /// A service answering each request with the next of `answers`: a status,
    /// a content type and a body, the connection closed after it.
    async fn service(answers: Vec<(u16, &'static str, String)>) -> (String, Arc<AtomicU32>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let at = format!("http://{}", listener.local_addr().expect("addr"));
        let asked = Arc::new(AtomicU32::new(0));
        let count = asked.clone();
        tokio::spawn(async move {
            for (status, kind, body) in answers {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut request = [0u8; 4096];
                let _ = socket.read(&mut request).await;
                count.fetch_add(1, Ordering::SeqCst);
                let head = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(body.as_bytes()).await;
            }
        });
        (at, asked)
    }

    fn render_service(url: String) -> RenderService {
        RenderService {
            client: reqwest::Client::new(),
            url,
            name: "render".into(),
            renders_per_card: 2,
            backoff: Backoff {
                first: Duration::from_millis(10),
                longest: Duration::from_millis(20),
                within: Duration::from_secs(5),
            },
            bounds: Bounds {
                silence: Duration::from_secs(5),
                waiting: Duration::from_secs(5),
            },
            warm_within: Duration::from_secs(5),
            token: None,
        }
    }

    fn lines(output: u32) -> String {
        let progress: Line<u32> = Line::Progress(Report {
            step: Step::Render,
            frames: 3,
            ..Report::default()
        });
        let done: Line<u32> = Line::Done { output };
        format!(
            "{}\n{}\n",
            serde_json::to_string(&progress).expect("line"),
            serde_json::to_string(&done).expect("line")
        )
    }

    /// **A full service is asked again; its answer in lines is the step's.**
    #[tokio::test]
    async fn a_segment_is_asked_until_served_and_heard_in_lines() {
        let (url, asked) = service(vec![
            (429, "text/plain", "Rate exceeded.".into()),
            (503, "text/plain", String::new()),
            (200, NDJSON, lines(42)),
        ])
        .await;
        let answer: u32 = render_service(url)
            .ask(
                "/segments",
                &serde_json::json!({"pack": "p"}),
                &Alone,
                Failed::for_good,
            )
            .await
            .expect("answer");
        assert_eq!(answer, 42);
        assert_eq!(asked.load(Ordering::SeqCst), 3);
    }

    /// A service that answers whole is read whole; its own failure is as
    /// the caller reads it.
    #[tokio::test]
    async fn a_whole_answer_and_a_refusal_are_read_as_they_come() {
        let (url, _) = service(vec![
            (200, "application/json", "7".into()),
            (500, "text/plain", "tiles the store lacks".into()),
        ])
        .await;
        let service = render_service(url);
        let whole: u32 = service
            .ask(
                "/compress",
                &serde_json::json!({}),
                &Alone,
                Failed::for_good,
            )
            .await
            .expect("whole");
        assert_eq!(whole, 7);
        let refused = service
            .ask::<u32>(
                "/compress",
                &serde_json::json!({}),
                &Alone,
                Failed::for_good,
            )
            .await
            .expect_err("refused");
        assert_eq!(refused.retry, Retry::Never);
        assert!(
            refused.why.contains("tiles the store lacks"),
            "{}",
            refused.why
        );
    }

    /// A warm-up past the film's first few asks nothing; a failed one is
    /// said, never a failure.
    #[tokio::test]
    async fn a_film_s_later_warm_ups_ask_nothing() {
        let (url, asked) = service(vec![(200, "text/plain", "up".into())]).await;
        let service = render_service(url);
        let first = service.warm(WarmUp { chunks: 3, nth: 0 }).await;
        assert!(first.contains("warmed in"), "{first}");
        let third = service.warm(WarmUp { chunks: 3, nth: 2 }).await;
        assert!(third.contains("not warmed"), "{third}");
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        let gone = render_service("http://127.0.0.1:9".into())
            .warm(WarmUp { chunks: 1, nth: 0 })
            .await;
        assert!(gone.contains("the segment starts it"), "{gone}");
    }
}
