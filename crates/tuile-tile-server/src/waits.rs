// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What a process is waiting on, and for how long.
//!
//! A read that never answers, a permit that is never given back, a channel
//! nobody drains: from outside they all look like a process that does
//! nothing. Each place that can wait for something it does not control opens a
//! [`Wait`] before the `await` and drops it after; [`Waits::snapshot`] then
//! says, per site, how many are waiting, and which has waited longest, on what.
//!
//! It only observes: nothing here is read by anything that decides. A wait
//! costs one short lock to open and one to close; the sites are I/O bound, so
//! that is lost in the noise (measured, see the bake's progress module).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Time as a duration since a fixed origin, so a test can hand in its own.
pub type Clock = Arc<dyn Fn() -> Duration + Send + Sync>;

struct Entry {
    site: &'static str,
    detail: String,
    since: Duration,
}

struct Inner {
    next: u64,
    open: std::collections::HashMap<u64, Entry>,
    /// Waits that ended, per site: what says the site moves while it waits.
    ended: std::collections::HashMap<&'static str, u64>,
}

/// The waits currently open.
pub struct Waits {
    clock: Clock,
    inner: Mutex<Inner>,
}

/// What one site is waiting on.
#[derive(Debug, Clone, PartialEq)]
pub struct SiteWaits {
    pub site: &'static str,
    pub waiting: usize,
    /// Waits of this site that have ended since the process began: if it
    /// rises, the site moves, however long the oldest wait has lasted.
    pub completed: u64,
    /// How long the one that has waited longest has waited.
    pub oldest: Duration,
    /// What that one waits for (a tile key, a tier, a layer).
    pub oldest_detail: String,
}

/// An open wait: closed when dropped.
#[must_use = "a wait is closed when it is dropped; bind it for the length of the await"]
pub struct Wait {
    waits: &'static Waits,
    id: u64,
}

impl Drop for Wait {
    fn drop(&mut self) {
        self.waits.close(self.id);
    }
}

impl Waits {
    pub fn new(clock: Clock) -> Self {
        Self {
            clock,
            inner: Mutex::new(Inner {
                next: 0,
                open: Default::default(),
                ended: Default::default(),
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn open(&self, site: &'static str, detail: String) -> u64 {
        let since = (self.clock)();
        let mut inner = self.lock();
        inner.next += 1;
        let id = inner.next;
        inner.open.insert(
            id,
            Entry {
                site,
                detail,
                since,
            },
        );
        id
    }

    fn close(&self, id: u64) {
        let mut inner = self.lock();
        if let Some(e) = inner.open.remove(&id) {
            *inner.ended.entry(e.site).or_default() += 1;
        }
    }

    /// Per site, sorted by name: how many wait and the oldest.
    pub fn snapshot(&self) -> Vec<SiteWaits> {
        let now = (self.clock)();
        let inner = self.lock();
        let mut sites: BTreeMap<&'static str, SiteWaits> = BTreeMap::new();
        for e in inner.open.values() {
            let age = now.saturating_sub(e.since);
            let s = sites.entry(e.site).or_insert_with(|| SiteWaits {
                site: e.site,
                waiting: 0,
                completed: inner.ended.get(e.site).copied().unwrap_or(0),
                oldest: Duration::ZERO,
                oldest_detail: String::new(),
            });
            s.waiting += 1;
            if age >= s.oldest {
                s.oldest = age;
                s.oldest_detail.clone_from(&e.detail);
            }
        }
        sites.into_values().collect()
    }
}

fn process_clock() -> Clock {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    let origin = *ORIGIN.get_or_init(Instant::now);
    Arc::new(move || origin.elapsed())
}

/// The process's waits.
pub fn waits() -> &'static Waits {
    static WAITS: OnceLock<Waits> = OnceLock::new();
    WAITS.get_or_init(|| Waits::new(process_clock()))
}

/// Opens a wait of the process at `site` (a fixed name of the place that
/// waits), on `detail` (what for).
pub fn waiting(site: &'static str, detail: impl Into<String>) -> Wait {
    let waits = waits();
    Wait {
        waits,
        id: waits.open(site, detail.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn leaked(clock: Clock) -> &'static Waits {
        Box::leak(Box::new(Waits::new(clock)))
    }

    #[test]
    fn the_oldest_wait_of_a_site_is_named_with_its_age_and_what_it_waits_for() {
        let t = Arc::new(AtomicU64::new(0));
        let tc = Arc::clone(&t);
        let w = leaked(Arc::new(move || {
            Duration::from_millis(tc.load(Ordering::Relaxed))
        }));
        let a = Wait {
            waits: w,
            id: w.open("tile.read", "mesh/a/1/2/3".into()),
        };
        t.store(4000, Ordering::Relaxed);
        let b = Wait {
            waits: w,
            id: w.open("tile.read", "mesh/b/4/5/6".into()),
        };
        let c = Wait {
            waits: w,
            id: w.open("tier.cap", "origin".into()),
        };
        t.store(9000, Ordering::Relaxed);
        let s = w.snapshot();
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].site, "tier.cap");
        assert_eq!(s[1].site, "tile.read");
        assert_eq!(s[1].waiting, 2);
        assert_eq!(s[1].oldest, Duration::from_secs(9));
        assert_eq!(s[1].oldest_detail, "mesh/a/1/2/3");
        drop(a);
        let s = w.snapshot();
        assert_eq!(s[1].waiting, 1);
        assert_eq!(s[1].completed, 1, "the first read ended");
        assert_eq!(s[1].oldest, Duration::from_secs(5));
        assert_eq!(s[1].oldest_detail, "mesh/b/4/5/6");
        drop((b, c));
        assert!(w.snapshot().is_empty(), "closed waits leave nothing");
    }
}
