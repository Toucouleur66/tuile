// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright lapoule.dev

//! A process told to stop finishes what it holds.
//!
//! A machine scaled in or replaced is told to stop, then killed once its
//! grace period is over. A bake killed half-way is lost: it is started again
//! from zero elsewhere. So being told to stop begins nothing new and lets
//! the steps in hand run to their end; the process exits once they have. A
//! second word does not wait.
//!
//! What "begins nothing new" means is the engine's: a production's `STOP`
//! object, a durable runtime's shutdown with a grace period, a workflow
//! worker's shutdown. This only joins the signal to it.

use std::future::Future;

/// Runs `work` until `stop` resolves, then calls `drain` — which begins
/// nothing new — and lets `work` run to its end. Returns early, with what
/// `work` gave, if it ends first.
pub async fn run_until<T>(
    work: impl Future<Output = T>,
    stop: impl Future<Output = ()>,
    drain: impl FnOnce(),
) -> T {
    let work = std::pin::pin!(work);
    let stop = std::pin::pin!(stop);
    match futures_util::future::select(work, stop).await {
        futures_util::future::Either::Left((done, _)) => done,
        futures_util::future::Either::Right(((), work)) => {
            drain();
            work.await
        }
    }
}

/// The signals that ask a process to stop: SIGTERM (a machine's manager, on
/// scale-in or rollout) and SIGINT (a terminal).
///
/// Registered when built, not when awaited: build it before anything slow,
/// so that a signal arriving during start-up is not lost.
#[cfg(unix)]
pub struct Termination {
    term: tokio::signal::unix::Signal,
    int: tokio::signal::unix::Signal,
}

#[cfg(unix)]
impl Termination {
    pub fn new() -> std::io::Result<Self> {
        use tokio::signal::unix::{signal, SignalKind};
        Ok(Self {
            term: signal(SignalKind::terminate())?,
            int: signal(SignalKind::interrupt())?,
        })
    }

    /// The next one received, by name.
    pub async fn next(&mut self) -> &'static str {
        tokio::select! {
            _ = self.term.recv() => "SIGTERM",
            _ = self.int.recv() => "SIGINT",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    /// **Told to stop, the work in hand ends**: the drain is called, and
    /// what the work gives is what it gives at its end, not cut short.
    #[tokio::test]
    async fn work_told_to_stop_is_drained_and_runs_to_its_end() {
        let drained = Arc::new(AtomicBool::new(false));
        let seen = drained.clone();
        let work = async move {
            // Begins steps until drained, then finishes the one in hand.
            let mut steps = 0;
            while !seen.load(Ordering::SeqCst) {
                steps += 1;
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
            steps + 1000
        };
        let stop = tokio::time::sleep(Duration::from_millis(20));
        let flag = drained.clone();
        let ended = run_until(work, stop, move || flag.store(true, Ordering::SeqCst)).await;
        assert!(drained.load(Ordering::SeqCst));
        assert!(ended > 1000, "the work ran to its end: {ended}");
    }

    /// Work that ends first is not drained.
    #[tokio::test]
    async fn work_that_ends_first_is_not_drained() {
        let mut drained = false;
        let ended = run_until(async { 7 }, std::future::pending(), || drained = true).await;
        assert_eq!(ended, 7);
        assert!(!drained);
    }
}
