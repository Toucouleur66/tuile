<!-- SPDX-License-Identifier: MIT OR Apache-2.0 -->
<!-- Copyright (c) lapoule.dev -->

# tuile-telemetry

Sends a viewer's performance numbers to a collector of the host's choosing,
while it runs: the engine's metrics over OTLP/HTTP from every platform, and
sampled CPU profiles to Pyroscope from a desktop.

**Nothing is sent unless an endpoint is configured** — there is no default
destination, in code, in a build or in a document. Both pushes can be
switched off and on again while the program runs ([`set_metrics`],
[`set_profiling`]; the viewer's menu, a steering URL).

## What is sent

- **Metrics**, every interval (15 s by default), cumulative from the
  process's start: every series [`tuile_metrics`] publishes, under the same
  names — the loads, the store, the frames, the uploads, the graphics
  budget's signals (`tuile_budget_*`: bytes per class against targets and
  limits, evictions, loads in flight, fallbacks, lost tiles, decide time) —
  plus the histograms recorded through the `metrics` facade: tile reads by
  place (`tuile_tiles_fetch_seconds{source, kind}`), frame time and interval
  (`tuile_frame_time_seconds`, `tuile_frame_interval_seconds`) and uploads
  per frame (`tuile_frame_uploads`). In a browser, each tile request's
  duration and bytes from the Performance API, `source="cache"` when the
  browser's cache answered.
- **The camera's pose**, at each push, from the last frame's camera (for a
  pair of eyes, the camera between them): one gauge each, no label —
  `tuile_camera_latitude_degrees`, `tuile_camera_longitude_degrees`,
  `tuile_camera_height_ellipsoid_meters`, `tuile_camera_altitude_meters`
  (above the ground under it, as the engine knows the ground),
  `tuile_camera_heading_degrees`, `tuile_camera_pitch_degrees`,
  `tuile_camera_roll_degrees`, `tuile_camera_fov_degrees` (vertical). The
  host hands it over with [`set_camera`] ([`CameraPose::of`] reads it off a
  `GlobeCamera`). **When telemetry is on, the camera's pose — position,
  height, orientation, field of view — is sent; nothing about the device's
  location.**
- **CPU profiles** (macOS and Linux, the `profiling` feature): pprof-rs
  samples at the configured rate, per thread, pushed to Pyroscope every ten
  seconds, tagged with the version, the commit and tag, the OS, the device
  class, the GPU and the launch's random identifier (`instance`, the metrics' too).
  Not on a phone, not in a browser.

- **`tracing` events**, as OTLP log records on the same `/v1/logs` push
  (native hosts, with the `native` feature; a browser keeps its events in
  its console): only the events of the targets the configuration names
  (`Config::log_targets`, `TUILE_TELEMETRY_LOG_TARGETS`, below) — each
  with its severity, its message as the body, its target and its fields as
  typed attributes (integers stay integers). See `tuile_telemetry::bridge`.

## What is never sent

**The device's own location is never sent**: a phone's or a browser's
geolocation, which a viewer may ask for to move the camera there, has no way
into a push — the pose is the camera's, wherever a person flew it. Nor any
source URL or user data. **One exception, by Laurent's decision (2026-11-23):
the graphics budget's decision log records (`/v1/logs`, `crate::logs`) carry
the address of the tile each decision is about (`tile` = `level/x/y`), which
reveals the place viewed**; they are sent only when a collector endpoint is
configured, as every push is, and a tile's address is never a metric label.
Two allow-lists are applied where the metrics leave:
the resource attributes ([`resource::ALLOWED`]: service name and version,
commit and tag (`vcs.ref.head.revision`, `vcs.ref.head.name`), OS, architecture, device class, GPU adapter and backend, a random
identifier drawn at each launch) and the metric labels
([`resource::ALLOWED_LABELS`], the engine's closed sets), and the camera's
series names ([`camera::CAMERA_METRICS`]: a `tuile_camera_*` series off it
is withheld). A series with any other label is withheld whole; an attribute
off the list is dropped.

## Configuration

One shape everywhere ([`Config`]); a native process reads the standard
variables:

| variable | meaning |
|---|---|
| `OTEL_EXPORTER_OTLP_ENDPOINT` | the collector's base URL (`/v1/metrics` and `/v1/logs` are appended); unset: nothing sent |
| `OTEL_EXPORTER_OTLP_HEADERS` | `Authorization=Bearer%20<token>`: the credential, as a header |
| `OTEL_RESOURCE_ATTRIBUTES` | extra attributes, allow-listed (`deployment.environment=…`) |
| `OTEL_SERVICE_NAME` | the service name, else the host's |
| `OTEL_METRIC_EXPORT_INTERVAL` | milliseconds between pushes (15000) |
| `OTEL_SDK_DISABLED=true` | nothing at all |
| `TUILE_PROFILING_ENDPOINT` | Pyroscope's base URL; unset: no profiles |
| `TUILE_PROFILING_HEADERS` | its headers; the OTLP headers when unset |
| `TUILE_PROFILING` | `on` (default with an endpoint) or `off`: offered in the menu, not started |
| `TUILE_PROFILING_HZ` | samples a second (100) |
| `TUILE_TELEMETRY_LOG_TARGETS` | the `tracing` events to send as log records: `target=level,target2=level`, e.g. `tuile_budget=debug`; unset or empty: none |

A credential is a header, never part of a URL: an endpoint with a query
string or a user name is refused. Header values are never printed.

## Sending `tracing` events

A host adds `tuile_telemetry::tracing_layer` once to the subscriber it installs, **next to
its own log layer, each with its own filter** (a filter on the whole
subscriber would stop the events before the bridge sees them):

```rust,ignore
use tracing_subscriber::prelude::*;
tracing_subscriber::registry()
    .with(tracing_subscriber::fmt::layer().with_filter(log_filter)) // RUST_LOG
    .with(tuile_telemetry::tracing_layer())                         // the collector
    .init();
```

[`start_native`] then arms it from `config.log_targets`. The value is a list
of `target=level` directives; a target matches itself and the targets that
start with it, and a bare level is refused (it would name every crate of the
process). **Naming a target is the statement that its events' fields are fit
to leave the machine**: they go as they are. Name none that carries a place,
a camera path or a person's data. With no value, no endpoint, or metrics
switched off, nothing is queued and nothing is formatted.

Guards: the targets of the HTTP stack that exports (`reqwest`, `hyper`, `h2`,
`rustls`, …) and of this crate are never sent whatever is named, so an export
cannot feed itself; at most 1024 records wait for the next push, the rest are
dropped without blocking the caller and counted in
`tuile_telemetry_log_records_dropped_total`; the host's own log keeps its own
filter. In the collector, the records are in the logs of the service
(`service.name`) with the attribute `target`: query by it.

Not covered: events raised before the telemetry starts are not sent; a host
whose subscriber is built elsewhere (a Bevy `LogPlugin`, a game engine's)
adds the layer itself (`custom_layer`); the viewer's configuration file has
no key for it yet.

## Example

```rust,no_run
# #[cfg(feature = "native")]
fn start(runtime: &tokio::runtime::Handle) {
    let config = tuile_telemetry::Config::from_vars(|k| std::env::var(k).ok())
        .unwrap_or_default();
    let identity = tuile_telemetry::Identity {
        service_name: "my-viewer",
        version: env!("CARGO_PKG_VERSION"),
        commit: tuile_telemetry::build::REVISION,
        ref_name: tuile_telemetry::build::REF_NAME,
        device_class: "desktop",
        realm: "native",
    };
    let registry = tuile_telemetry::start_native(runtime, &config, identity);
    // The Prometheus endpoint and the push, from one recorder.
    tuile_metrics::serve_with(runtime, true, registry.map(|r| Box::new(r) as _));
    tuile_telemetry::ready();
}
```

## Where it sits

Depends on `tuile-core` and `tuile-metrics`. Used by `tuile-viewer` (desktop,
phone, page) and `tuile-bevy`. The encoding is OTLP/JSON, one encoder for
every platform so that a page and a desktop send the same shapes.

## Features

- `native`: the push from a native process, on a tokio runtime.
- `profiling`: CPU profiles to Pyroscope (macOS and Linux).

## Documentation

- [`docs/01-architecture.md`](https://github.com/lapoule-dev/tuile/blob/main/docs/01-architecture.md)
