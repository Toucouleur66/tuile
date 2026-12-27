// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The library's own counters of what it let go of, readable from the store.
//!
//! The disk tier reports through a metrics registry the host hands it, and
//! reports to nothing by default: an entry that does not fit its write
//! buffer is dropped and the only trace is a counter that no one reads. This
//! registry keeps every counter the library registers, in memory, so the
//! store can say how many writes the library dropped.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use mixtrics::metrics::{
    BoxedCounter, BoxedCounterVec, BoxedGaugeVec, BoxedHistogramVec, CounterOps, CounterVecOps,
    RegistryOps,
};
use mixtrics::registry::noop::NoopMetricsRegistry;

/// The label of the counter of entries that did not fit the flusher's write
/// buffer (`storage_queue_buffer_overflow`).
const BUFFER_OVERFLOW: &str = "buffer_overflow";
/// The label of the counter of entries the flusher's queue refused above its
/// size threshold (`storage_queue_channel_overflow`).
const CHANNEL_OVERFLOW: &str = "channel_overflow";

type Counts = Arc<Mutex<HashMap<String, Arc<AtomicU64>>>>;

/// A registry that counts and forgets everything but counters.
#[derive(Debug, Clone, Default)]
pub(crate) struct Counters {
    counts: Counts,
    /// Run each time the library starts to reclaim a block: for the tests.
    #[cfg(test)]
    pub(crate) reclaiming: Option<tests::Reclaiming>,
}

impl Counters {
    /// Entries the library dropped instead of writing: past its write buffer
    /// or past its queue's threshold.
    pub(crate) fn dropped(&self) -> u64 {
        let counts = self.counts.lock().expect("counters lock");
        counts
            .iter()
            .filter(|(labels, _)| {
                labels
                    .split('/')
                    .any(|label| label == BUFFER_OVERFLOW || label == CHANNEL_OVERFLOW)
            })
            .map(|(_, count)| count.load(Ordering::Relaxed))
            .sum()
    }
}

#[derive(Debug)]
struct Count(Arc<AtomicU64>);

impl CounterOps for Count {
    fn increase(&self, value: u64) {
        self.0.fetch_add(value, Ordering::Relaxed);
    }
}

#[derive(Debug)]
struct CountVec(Counts);

impl CounterVecOps for CountVec {
    fn counter(&self, labels: &[Cow<'static, str>]) -> BoxedCounter {
        let key = labels.join("/");
        let mut counts = self.0.lock().expect("counters lock");
        Box::new(Count(Arc::clone(counts.entry(key).or_default())))
    }
}

impl RegistryOps for Counters {
    fn register_counter_vec(
        &self,
        _: Cow<'static, str>,
        _: Cow<'static, str>,
        _: &'static [&'static str],
    ) -> BoxedCounterVec {
        Box::new(CountVec(Arc::clone(&self.counts)))
    }

    fn register_gauge_vec(
        &self,
        name: Cow<'static, str>,
        desc: Cow<'static, str>,
        labels: &'static [&'static str],
    ) -> BoxedGaugeVec {
        #[cfg(test)]
        if let Some(reclaiming) = &self.reclaiming {
            return Box::new(reclaiming.clone());
        }
        NoopMetricsRegistry.register_gauge_vec(name, desc, labels)
    }

    fn register_histogram_vec(
        &self,
        name: Cow<'static, str>,
        desc: Cow<'static, str>,
        labels: &'static [&'static str],
    ) -> BoxedHistogramVec {
        NoopMetricsRegistry.register_histogram_vec(name, desc, labels)
    }

    fn register_histogram_vec_with_buckets(
        &self,
        name: Cow<'static, str>,
        desc: Cow<'static, str>,
        labels: &'static [&'static str],
        buckets: Vec<f64>,
    ) -> BoxedHistogramVec {
        NoopMetricsRegistry.register_histogram_vec_with_buckets(name, desc, labels, buckets)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use mixtrics::metrics::{BoxedGauge, GaugeOps, GaugeVecOps};

    /// What a test runs as the library starts to reclaim a block: **on the
    /// library's own task, with the lock of its blocks held**, one step
    /// before it spawns the reclaim (foyer-storage 0.22.3,
    /// `engine/block/manager.rs`, `BlockManager::reclaim_if_needed`).
    #[derive(Clone)]
    pub(crate) struct Reclaiming(pub(crate) Arc<dyn Fn() + Send + Sync>);

    impl std::fmt::Debug for Reclaiming {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("Reclaiming")
        }
    }

    impl GaugeVecOps for Reclaiming {
        fn gauge(&self, labels: &[Cow<'static, str>]) -> BoxedGauge {
            if labels.iter().any(|label| label == "reclaiming") {
                Box::new(self.clone())
            } else {
                Box::new(NoopMetricsRegistry)
            }
        }
    }

    impl GaugeOps for Reclaiming {
        fn increase(&self, _: u64) {
            (self.0)();
        }
        fn decrease(&self, _: u64) {}
        fn absolute(&self, _: u64) {}
    }
}
