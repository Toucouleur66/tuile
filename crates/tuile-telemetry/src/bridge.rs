// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `tracing` events as OTLP log records, on the logs push that already
//! exists ([`crate::logs`], `/v1/logs`, the same resource, the same interval).
//!
//! The host adds [`tracing_layer`] to the subscriber it installs, once,
//! beside its own log layer; [`crate::start_native`] arms it with the
//! configuration's [`Config::log_targets`](crate::Config::log_targets). Until
//! then, and whenever that value is empty or no endpoint is configured, the
//! layer rejects every event at its filter: nothing is formatted, nothing is
//! allocated, nothing is queued.
//!
//! # Choosing what is sent
//!
//! A list of directives, `target=level` separated by commas, the syntax of
//! `RUST_LOG`'s `target=level` part:
//!
//! ```text
//! tuile_budget=debug                      everything the budget says, from DEBUG up
//! tuile_budget::reread=debug,tuile_det=info
//! ```
//!
//! A target matches itself and every target whose name starts with it
//! (`tuile_budget` takes `tuile_budget::reread`). **A directive must name
//! a target**: a bare level (`debug`) would name every target of every crate
//! in the process and is refused. **Naming a target is the statement that its
//! events' fields are fit to leave the machine**: the bridge sends them as
//! they are, every field as an attribute. Do not name a target whose fields
//! carry a place, a camera path or a user's data.
//!
//! # What is sent
//!
//! One record per event: severity from the level, the `message` field as the
//! body, the target as the attribute `target`, every other field as an
//! attribute of its own type (integers stay integers, floats and booleans
//! too, anything else its `Debug` text, at most [`MAX_FIELDS`] fields and
//! [`MAX_TEXT`] characters each), the time of the event.
//!
//! # Guards
//!
//! - **No loop.** The targets of the HTTP stack that exports and of this
//!   crate ([`never_sent`]) are refused whatever the configuration names, so
//!   an event raised while exporting is never exported.
//! - **Bounded.** At most [`QUEUE_CAPACITY`] records wait for the next push;
//!   beyond that, or when the queue's lock is held, a record is dropped, not
//!   waited for — a frame never blocks on telemetry — and the drops are
//!   counted in `tuile_telemetry_log_records_dropped_total` at the next push.
//! - **Free when rejected.** The filter is a per-layer filter: a rejected
//!   event costs a level check and a target match, and no other layer of the
//!   host's subscriber (its own `RUST_LOG`) sees a change in what it gets.
//! - **Off with the metrics.** [`crate::set_metrics`]`(false)` stops the
//!   queueing too.
//!
//! The web build has no bridge: a page's events stay in its console.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

use serde_json::{json, Value as Json};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_subscriber::filter::{Filtered, Targets};
use tracing_subscriber::layer::{Context, Filter, Layer};
use tracing_subscriber::registry::LookupSpan;

/// Records waiting for the next push, at most: the cap per interval.
pub const QUEUE_CAPACITY: usize = 1024;

/// Fields of one event kept as attributes.
pub const MAX_FIELDS: usize = 32;

/// Characters of one text value kept.
pub const MAX_TEXT: usize = 2048;

/// The counter of records dropped for want of room.
pub const DROPPED_METRIC: &str = "tuile_telemetry_log_records_dropped_total";

/// Targets (a name and the modules under it) the bridge never sends: this
/// crate, and the stack an export goes through. An event of theirs, raised
/// while a push is in flight, would be queued for the next push, which would
/// raise more.
const NEVER_SENT: &[&str] = &[
    "tuile_telemetry",
    "reqwest",
    "hyper",
    "hyper_util",
    "h2",
    "http",
    "http_body",
    "tower",
    "tower_http",
    "rustls",
    "tokio_rustls",
    "native_tls",
    "tokio",
    "runtime",
    "mio",
    "want",
    "tracing",
    "log",
];

/// Whether `target` is one the bridge never sends, whatever is configured.
pub fn never_sent(target: &str) -> bool {
    NEVER_SENT.iter().any(|name| {
        target == *name
            || target
                .strip_prefix(name)
                .is_some_and(|rest| rest.starts_with("::"))
    })
}

/// `text` as the targets to send: `target=level,…`, each directive naming a
/// target. A bare level, or an empty target, is refused — it would name
/// everything. `Err` says which directive, by position.
pub fn parse_targets(text: &str) -> Result<Targets, String> {
    for (i, part) in text
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .enumerate()
    {
        let bare_level = part.eq_ignore_ascii_case("off") || part.parse::<Level>().is_ok();
        let unnamed = part
            .split_once('=')
            .is_some_and(|(t, _)| t.trim().is_empty());
        if bare_level || unnamed {
            return Err(format!(
                "directive {} names no target: write target=level",
                i + 1
            ));
        }
    }
    text.parse::<Targets>().map_err(|e| e.to_string())
}

/// What the layer and its filter share: the targets, the queue, the count.
#[derive(Debug, Default)]
pub(crate) struct Shared {
    armed: AtomicBool,
    targets: RwLock<Option<Targets>>,
    queue: Mutex<Vec<Json>>,
    queued: AtomicUsize,
    dropped: AtomicU64,
}

impl Shared {
    /// Stops sending, and forgets what waits.
    pub(crate) fn disarm(&self) {
        self.armed.store(false, Ordering::Relaxed);
        if let Ok(mut t) = self.targets.write() {
            *t = None;
        }
        if let Ok(mut q) = self.queue.lock() {
            q.clear();
            self.queued.store(0, Ordering::Relaxed);
        }
    }

    /// Starts sending the events `directives` name. Empty or absent: nothing
    /// is sent. `Err` when they cannot be read (and nothing is sent).
    pub(crate) fn arm(&self, directives: Option<&str>) -> Result<bool, String> {
        self.disarm();
        // Only separators and blanks name nothing: empty, as unset is.
        let Some(text) = directives
            .map(str::trim)
            .filter(|t| t.split(',').any(|part| !part.trim().is_empty()))
        else {
            return Ok(false);
        };
        let targets = parse_targets(text)?;
        if let Ok(mut t) = self.targets.write() {
            *t = Some(targets);
        }
        self.armed.store(true, Ordering::Relaxed);
        Ok(true)
    }

    /// Whether the bridge wants an event with this metadata.
    fn wants(&self, meta: &Metadata<'_>) -> bool {
        if !meta.is_event() || !self.armed.load(Ordering::Relaxed) || !crate::metrics_on() {
            return false;
        }
        let target = meta.target();
        if never_sent(target) {
            return false;
        }
        self.targets.read().is_ok_and(|t| {
            t.as_ref()
                .is_some_and(|t| t.would_enable(target, meta.level()))
        })
    }

    fn push(&self, record: Json) {
        match self.queue.try_lock() {
            Ok(mut q) if q.len() < QUEUE_CAPACITY => {
                q.push(record);
                self.queued.store(q.len(), Ordering::Relaxed);
            }
            _ => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// The records queued since the last call, and how many were dropped.
    pub(crate) fn take(&self) -> (Vec<Json>, u64) {
        let records = self
            .queue
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        self.queued.store(0, Ordering::Relaxed);
        (records, self.dropped.swap(0, Ordering::Relaxed))
    }
}

/// The process's bridge: the one [`tracing_layer`] feeds and the push drains.
pub(crate) fn global() -> &'static Arc<Shared> {
    static GLOBAL: OnceLock<Arc<Shared>> = OnceLock::new();
    GLOBAL.get_or_init(Arc::default)
}

/// Adds the dropped records' count to the registry's counter.
pub(crate) fn report_dropped(registry: &crate::Registry, dropped: u64) {
    if dropped > 0 {
        metrics::with_local_recorder(registry, || {
            metrics::counter!(DROPPED_METRIC).increment(dropped);
        });
    }
}

/// The layer that carries events to the logs push. Add it to the subscriber
/// the host installs, next to its own log layer; it sends nothing until
/// [`crate::start_native`] is given log targets and an endpoint. It is a
/// per-layer filter's layer: the other layers see exactly what they saw.
///
/// ```ignore
/// use tracing_subscriber::prelude::*;
/// tracing_subscriber::registry()
///     .with(tracing_subscriber::fmt::layer().with_filter(env_filter))
///     .with(tuile_telemetry::tracing_layer())
///     .init();
/// ```
///
/// The host's own filter must be per-layer too (`.with_filter(env_filter)` on
/// its log layer): a filter set on the whole subscriber would stop the events
/// the bridge is asked for before they reach it.
pub fn tracing_layer<S>() -> impl Layer<S> + Send + Sync + 'static
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    layer_on(global())
}

pub(crate) fn layer_on<S>(shared: &Arc<Shared>) -> Filtered<Bridge, Gate, S>
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    Bridge {
        shared: Arc::clone(shared),
    }
    .with_filter(Gate {
        shared: Arc::clone(shared),
    })
}

/// The per-layer filter: the targets, and the guards.
pub(crate) struct Gate {
    shared: Arc<Shared>,
}

impl<S> Filter<S> for Gate {
    fn enabled(&self, meta: &Metadata<'_>, _: &Context<'_, S>) -> bool {
        self.shared.wants(meta)
    }
}

/// The layer proper: builds a record from an event the filter let through.
pub(crate) struct Bridge {
    shared: Arc<Shared>,
}

impl<S: Subscriber> Layer<S> for Bridge {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        // Full: count, and spend nothing on a record that cannot be kept.
        if self.shared.queued.load(Ordering::Relaxed) >= QUEUE_CAPACITY {
            self.shared.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let meta = event.metadata();
        let mut fields = Fields::default();
        event.record(&mut fields);
        let (number, text) = severity(meta.level());
        let now = crate::unix_nanos().to_string();
        let mut attributes = vec![attribute("target", json!({ "stringValue": meta.target() }))];
        attributes.extend(fields.attributes);
        self.shared.push(json!({
            "timeUnixNano": now,
            "observedTimeUnixNano": now,
            "severityNumber": number,
            "severityText": text,
            "body": { "stringValue": fields.body.unwrap_or_else(|| meta.target().to_owned()) },
            "attributes": attributes,
        }));
    }
}

fn severity(level: &Level) -> (u8, &'static str) {
    match *level {
        Level::TRACE => (1, "TRACE"),
        Level::DEBUG => (5, "DEBUG"),
        Level::INFO => (9, "INFO"),
        Level::WARN => (13, "WARN"),
        Level::ERROR => (17, "ERROR"),
    }
}

fn attribute(key: &str, value: Json) -> Json {
    json!({ "key": key, "value": value })
}

fn clipped(text: &str) -> String {
    text.chars().take(MAX_TEXT).collect()
}

/// An event's fields, as OTLP attributes with their own types.
#[derive(Default)]
struct Fields {
    body: Option<String>,
    attributes: Vec<Json>,
}

impl Fields {
    fn add(&mut self, field: &Field, value: Json) {
        if self.attributes.len() < MAX_FIELDS {
            self.attributes.push(attribute(field.name(), value));
        }
    }
}

impl Visit for Fields {
    fn record_i64(&mut self, field: &Field, value: i64) {
        // OTLP/JSON writes a 64-bit integer as a string.
        self.add(field, json!({ "intValue": value.to_string() }));
    }
    fn record_u64(&mut self, field: &Field, value: u64) {
        let v = match i64::try_from(value) {
            Ok(v) => json!({ "intValue": v.to_string() }),
            Err(_) => json!({ "stringValue": value.to_string() }),
        };
        self.add(field, v);
    }
    fn record_f64(&mut self, field: &Field, value: f64) {
        let v = if value.is_finite() {
            json!({ "doubleValue": value })
        } else {
            json!({ "stringValue": value.to_string() })
        };
        self.add(field, v);
    }
    fn record_bool(&mut self, field: &Field, value: bool) {
        self.add(field, json!({ "boolValue": value }));
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.body = Some(clipped(value));
        } else {
            self.add(field, json!({ "stringValue": clipped(value) }));
        }
    }
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let text = clipped(&format!("{value:?}"));
        if field.name() == "message" {
            self.body = Some(text);
        } else {
            self.add(field, json!({ "stringValue": text }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logs;
    use crate::{Registry, Resource};
    use tracing_subscriber::prelude::*;

    /// What a collector would be sent for the queue's records now.
    fn sent(shared: &Shared) -> Vec<Json> {
        let (records, _) = shared.take();
        let body = logs::encode_with(&Resource::default(), &Default::default(), records, 7);
        let Some(body) = body else {
            return Vec::new();
        };
        let v: Json = serde_json::from_str(&body).expect("JSON");
        v["resourceLogs"][0]["scopeLogs"][0]["logRecords"]
            .as_array()
            .expect("records")
            .clone()
    }

    fn armed(directives: &str) -> Arc<Shared> {
        let shared = Arc::new(Shared::default());
        shared.arm(Some(directives)).expect("directives");
        shared
    }

    fn within<R>(shared: &Arc<Shared>, f: impl FnOnce() -> R) -> R {
        let subscriber = tracing_subscriber::registry().with(layer_on(shared));
        tracing::subscriber::with_default(subscriber, f)
    }

    fn attr(record: &Json, key: &str) -> Json {
        record["attributes"]
            .as_array()
            .expect("attributes")
            .iter()
            .find(|a| a["key"] == key)
            .map(|a| a["value"].clone())
            .unwrap_or(Json::Null)
    }

    /// An event at a named target and level is one record: severity, body,
    /// target, and its fields with their types.
    #[test]
    fn an_enabled_event_is_one_typed_record() {
        let shared = armed("tuile_budget=debug");
        within(&shared, || {
            tracing::debug!(
                target: "tuile_budget::reread",
                tiles = 7_i64,
                bytes = 5_000_000_000_u64,
                ratio = 0.5_f64,
                fresh = true,
                kind = "drape",
                "reread decided"
            );
        });
        let records = sent(&shared);
        assert_eq!(records.len(), 1);
        let r = &records[0];
        assert_eq!(r["severityNumber"], 5);
        assert_eq!(r["severityText"], "DEBUG");
        assert_eq!(r["body"]["stringValue"], "reread decided");
        assert!(r["timeUnixNano"].as_str().is_some_and(|t| t != "0"));
        assert_eq!(attr(r, "target")["stringValue"], "tuile_budget::reread");
        assert_eq!(attr(r, "tiles")["intValue"], "7");
        assert_eq!(attr(r, "bytes")["intValue"], "5000000000");
        assert_eq!(attr(r, "ratio")["doubleValue"], 0.5);
        assert_eq!(attr(r, "fresh")["boolValue"], true);
        assert_eq!(attr(r, "kind")["stringValue"], "drape");
    }

    /// Another target, a lower level, a span: nothing.
    #[test]
    fn what_the_directives_do_not_name_is_not_sent() {
        let shared = armed("tuile_budget=debug,tuile_det=info");
        within(&shared, || {
            tracing::debug!(target: "other_crate", "elsewhere");
            tracing::trace!(target: "tuile_budget::reread", "too low");
            tracing::debug!(target: "tuile_det", "below its level");
            let _span = tracing::debug_span!(target: "tuile_budget", "a span").entered();
        });
        assert!(sent(&shared).is_empty());
        within(&shared, || {
            tracing::info!(target: "tuile_det", "named");
            tracing::error!(target: "tuile_budget::sim::a", "named too");
        });
        assert_eq!(sent(&shared).len(), 2);
    }

    /// An empty value sends nothing, an unarmed bridge sends nothing, and a
    /// value that names no target is refused.
    #[test]
    fn nothing_is_sent_without_directives() {
        let unarmed = Arc::new(Shared::default());
        within(&unarmed, || tracing::error!("not armed"));
        assert!(sent(&unarmed).is_empty());
        for none in [None, Some(""), Some("  , ")] {
            let shared = Arc::new(Shared::default());
            assert_eq!(shared.arm(none), Ok(false));
            within(&shared, || tracing::error!(target: "tuile_budget", "empty"));
            assert!(sent(&shared).is_empty());
        }
        for bare in ["debug", "tuile_budget=debug,info", "=debug", "off"] {
            let shared = Arc::new(Shared::default());
            assert!(shared.arm(Some(bare)).is_err(), "{bare}");
            within(
                &shared,
                || tracing::error!(target: "tuile_budget", "refused"),
            );
            assert!(sent(&shared).is_empty(), "{bare}");
        }
        assert!(parse_targets("tuile_budget").is_ok());
        assert!(parse_targets("tuile_budget=nonsense").is_err());
    }

    /// The export's own stack and this crate are never sent, even when the
    /// configuration names them.
    #[test]
    fn the_export_s_own_events_are_never_exported() {
        let shared = armed(
            "reqwest=trace,hyper=trace,hyper_util::client=trace,h2=trace,rustls=trace,\
             tokio=trace,tuile_telemetry=trace,tuile_telemetry::native=trace,tuile_budget=trace",
        );
        within(&shared, || {
            macro_rules! shout {
                ($($t:literal),*) => { $( tracing::error!(target: $t, "x"); )* };
            }
            shout!(
                "reqwest::connect",
                "hyper::proto::h1",
                "hyper_util::client::legacy",
                "h2::codec",
                "rustls::client",
                "tokio::runtime",
                "tuile_telemetry",
                "tuile_telemetry::native"
            );
            tracing::error!(target: "tuile_budget", "kept");
        });
        let records = sent(&shared);
        assert_eq!(records.len(), 1, "{records:?}");
        assert_eq!(records[0]["body"]["stringValue"], "kept");
        assert!(never_sent("hyper::x") && never_sent("h2") && !never_sent("hyperbole"));
    }

    /// The queue holds [`QUEUE_CAPACITY`] records; the rest are dropped,
    /// counted once, and reach the registry as a counter.
    #[test]
    fn a_full_queue_drops_and_counts() {
        let shared = armed("tuile_budget=debug");
        let extra = 5;
        within(&shared, || {
            for i in 0..(QUEUE_CAPACITY + extra) {
                tracing::debug!(target: "tuile_budget", i, "event");
            }
        });
        let (records, dropped) = shared.take();
        assert_eq!(records.len(), QUEUE_CAPACITY);
        assert_eq!(dropped, extra as u64);
        assert_eq!(shared.take().1, 0, "counted once");
        // Room again once taken.
        within(&shared, || tracing::debug!(target: "tuile_budget", "again"));
        assert_eq!(shared.take().0.len(), 1);

        let registry = Registry::new();
        report_dropped(&registry, dropped);
        let point = registry
            .snapshot()
            .into_iter()
            .find(|p| p.name == DROPPED_METRIC)
            .expect("the counter");
        assert_eq!(point.value, crate::registry::Value::Counter(dropped));
        assert!(point.labels.is_empty());
    }

    /// A held queue lock is a drop, not a wait.
    #[test]
    fn a_held_lock_never_blocks_the_caller() {
        let shared = armed("tuile_budget=debug");
        let guard = shared.queue.lock().expect("lock");
        within(
            &shared,
            || tracing::debug!(target: "tuile_budget", "contended"),
        );
        drop(guard);
        let (records, dropped) = shared.take();
        assert!(records.is_empty());
        assert_eq!(dropped, 1);
    }

    /// A value that formats itself, to see whether anything did.
    struct Formats(Arc<AtomicUsize>);
    impl std::fmt::Debug for Formats {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            self.0.fetch_add(1, Ordering::Relaxed);
            f.write_str("formatted")
        }
    }

    /// A rejected event is never formatted; an accepted one is.
    #[test]
    fn a_rejected_event_costs_no_formatting() {
        let shared = armed("tuile_budget=debug");
        let formatted = Arc::new(AtomicUsize::new(0));
        within(&shared, || {
            tracing::debug!(target: "other_crate", v = ?Formats(formatted.clone()), "no");
            tracing::trace!(target: "tuile_budget", v = ?Formats(formatted.clone()), "no");
            tracing::error!(target: "reqwest", v = ?Formats(formatted.clone()), "no");
        });
        assert_eq!(formatted.load(Ordering::Relaxed), 0);
        within(&shared, || {
            tracing::debug!(target: "tuile_budget", v = ?Formats(formatted.clone()), "yes");
        });
        assert_eq!(formatted.load(Ordering::Relaxed), 1);
    }

    #[derive(Clone, Default)]
    struct Captured(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Captured {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("log").extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The host's log layer, with its own filter, keeps what it logs; the
    /// bridge gets what the directives name, beyond the host's filter.
    #[test]
    fn the_host_s_own_log_keeps_working_alongside() {
        let shared = armed("tuile_budget=debug");
        let captured = Captured::default();
        let writer = captured.clone();
        let host_filter: tracing_subscriber::EnvFilter = "info".parse().expect("filter");
        let subscriber = tracing_subscriber::registry()
            .with(
                tracing_subscriber::fmt::layer()
                    .with_ansi(false)
                    .with_writer(move || writer.clone())
                    .with_filter(host_filter),
            )
            .with(layer_on(&shared));
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(target: "host_app", "hello from the host");
            tracing::debug!(target: "tuile_budget::reread", "for the collector only");
            tracing::info!(target: "tuile_budget", "for both");
        });
        let log = String::from_utf8(captured.0.lock().expect("log").clone()).expect("utf-8");
        assert!(log.contains("hello from the host"), "{log}");
        assert!(log.contains("for both"), "{log}");
        assert!(!log.contains("for the collector only"), "{log}");
        let bodies: Vec<_> = sent(&shared)
            .iter()
            .map(|r| r["body"]["stringValue"].clone())
            .collect();
        assert_eq!(bodies, ["for the collector only", "for both"]);
    }
}
