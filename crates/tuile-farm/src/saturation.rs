// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright lapoule.dev

//! A service with no instance free is saturated, not failing.
//!
//! Several films made at once ask a render service for more cards than it
//! has; it answers that it is full (429, 503, or a 500 saying no instance
//! could be found). Spent as retries, those answers use up a step's tries in
//! minutes, and the film fails for want of a card that comes free a little
//! later.
//!
//! So an answer that says the service is full ([`is_full`]) is asked again
//! *inside the try*: the engine never sees it, and its tries stay for real
//! failures, which keep their retry policy. The asks are spaced by a
//! [`Backoff`] and bounded by a total wait ([`Backoff::within`]); a service
//! still full past it ends the try in a [`Saturated`] failure that is not
//! tried again — the service has been full for that long, and another try
//! would only wait again.

use std::future::Future;
use std::time::Duration;

use tuile_film::make::Failed;

/// Whether an answer says the service has no instance free for the request:
/// 429 (at its instance ceiling, its queue full), 503 (an instance starting
/// or ending), and a 500 whose body says no instance was available.
pub fn is_full(status: u16, body: &str) -> bool {
    match status {
        429 | 503 => true,
        500 => body.contains("no available instance"),
        _ => false,
    }
}

/// How the asks of a full service are spaced, and how long they may go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Backoff {
    /// The wait after the first full answer, doubled after each next one.
    pub first: Duration,
    /// The longest wait between two asks.
    pub longest: Duration,
    /// How long the asks may go on, all together.
    pub within: Duration,
}

impl Backoff {
    /// The wait after the `n`-th full answer (1 for the first).
    pub fn wait(&self, n: u32) -> Duration {
        let doubled = self
            .first
            .saturating_mul(2u32.saturating_pow(n.saturating_sub(1)));
        doubled.min(self.longest)
    }
}

/// A service that stayed full past the bound: the try's failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the {service} service was full for {} s ({asks} asks; last: {last})", .waited.as_secs())]
pub struct Saturated {
    pub service: String,
    pub asks: u32,
    pub waited: Duration,
    pub last: String,
}

impl From<Saturated> for Failed {
    /// Not tried again: the next try would only wait again.
    fn from(saturated: Saturated) -> Self {
        Failed::for_good(saturated.to_string())
    }
}

/// An answer, as far as a full service goes: what it said, when it says
/// the service has no instance free.
pub trait Answered {
    fn full(&self) -> Option<String>;
}

/// A status and a body read whole.
impl Answered for (u16, String) {
    fn full(&self) -> Option<String> {
        let (status, body) = self;
        is_full(*status, body).then(|| format!("{status}: {}", body.trim()))
    }
}

/// Why an ask ended without an answer.
#[derive(Debug, thiserror::Error)]
pub enum Unserved<E> {
    /// The service stayed full.
    #[error(transparent)]
    Saturated(Saturated),
    /// The ask itself failed: the connection, the token.
    #[error(transparent)]
    Ask(E),
}

/// `ask` until its answer is not a full service's: that answer, or
/// [`Saturated`] once `backoff.within` has gone by, the waits never past it.
/// An error of the ask itself is returned as it is.
pub async fn ask_until_served<A, E, F, Fut>(
    backoff: Backoff,
    service: &str,
    mut ask: F,
) -> Result<A, Unserved<E>>
where
    A: Answered,
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<A, E>>,
{
    let began = tokio::time::Instant::now();
    let mut full = 0;
    loop {
        let answer = ask().await.map_err(Unserved::Ask)?;
        let Some(said) = answer.full() else {
            return Ok(answer);
        };
        full += 1;
        let waited = began.elapsed();
        let left = backoff.within.saturating_sub(waited);
        if left.is_zero() {
            return Err(Unserved::Saturated(Saturated {
                service: service.to_string(),
                asks: full,
                waited,
                last: said,
            }));
        }
        let wait = backoff.wait(full).min(left);
        tracing::warn!(
            service,
            full,
            wait_s = wait.as_secs(),
            said,
            "saturated: the service has no instance free, asked again"
        );
        tokio::time::sleep(wait).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use tuile_film::make::Retry;

    #[test]
    fn a_full_service_is_told_from_a_failing_one() {
        assert!(is_full(429, "Rate exceeded."));
        assert!(is_full(503, ""));
        assert!(is_full(
            500,
            "The request failed because there was no available instance."
        ));
        assert!(!is_full(500, "panicked at the render"));
        assert!(!is_full(404, ""));
        assert!(!is_full(200, "no available instance"));
    }

    #[test]
    fn the_waits_double_up_to_the_longest() {
        let backoff = Backoff {
            first: Duration::from_secs(10),
            longest: Duration::from_secs(60),
            within: Duration::from_secs(3600),
        };
        let waits: Vec<u64> = (1..=5).map(|n| backoff.wait(n).as_secs()).collect();
        assert_eq!(waits, [10, 20, 40, 60, 60]);
        assert_eq!(backoff.wait(u32::MAX), Duration::from_secs(60));
    }

    /// **A full service is asked again inside the try**, until it serves:
    /// the try never sees the full answers.
    #[tokio::test(start_paused = true)]
    async fn a_full_service_is_asked_again_until_it_serves() {
        let asks = AtomicU32::new(0);
        let backoff = Backoff {
            first: Duration::from_secs(10),
            longest: Duration::from_secs(60),
            within: Duration::from_secs(3600),
        };
        let served = ask_until_served(backoff, "render", || {
            let n = asks.fetch_add(1, Ordering::SeqCst);
            async move {
                Ok::<_, String>(match n {
                    0..=2 => (429, "Rate exceeded.".to_string()),
                    _ => (200, "segment".to_string()),
                })
            }
        })
        .await
        .expect("served");
        assert_eq!(served, (200, "segment".to_string()));
        assert_eq!(asks.load(Ordering::SeqCst), 4);
    }

    /// **Full past its bound, the try fails for good**, never waiting past
    /// the bound; an error of the ask itself is not a full service.
    #[tokio::test(start_paused = true)]
    async fn a_service_full_past_its_bound_fails_the_try_for_good() {
        let backoff = Backoff {
            first: Duration::from_secs(10),
            longest: Duration::from_secs(60),
            within: Duration::from_secs(100),
        };
        let began = tokio::time::Instant::now();
        let ended = ask_until_served(backoff, "render", || async {
            Ok::<_, String>((503, String::new()))
        })
        .await;
        let Err(Unserved::Saturated(saturated)) = ended else {
            panic!("saturated: {ended:?}");
        };
        assert_eq!(
            began.elapsed(),
            Duration::from_secs(100),
            "never past the bound"
        );
        assert_eq!(saturated.asks, 5, "10 + 20 + 40 + 30 s of waits");
        let failed: Failed = saturated.into();
        assert_eq!(failed.retry, Retry::Never);
        assert!(failed.why.contains("full for 100 s"), "{}", failed.why);

        let refused = ask_until_served::<(u16, String), _, _, _>(backoff, "render", || async {
            Err("connection refused")
        })
        .await;
        assert!(matches!(refused, Err(Unserved::Ask("connection refused"))));
    }
}
