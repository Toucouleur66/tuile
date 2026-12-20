// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Writes a camera path through waypoints: the curve, the look and the
//! speed made from them ([`tuile_tape::waypoints`]).
//!
//! ```text
//! cargo run -p tuile-tape --bin tuile-tape -- path path.mcap \
//!     <seconds|natural> <fps> <fovy-deg> <start-utc|none> \
//!     <waypoint> <waypoint> [<waypoint>...]
//! ```
//!
//! A waypoint is `<lon>,<lat>,<height>:<heading>,<pitch>[:<speed>]`:
//! degrees, metres over the WGS84 ellipsoid, a heading from north through
//! east and a pitch over the horizon in degrees, a speed in metres a
//! second. The first and the last state a speed, zero for a camera at rest.
//! The speeds are all scaled by one factor so that the film lasts the
//! seconds asked for; `natural` asks for the duration at which they hold as
//! stated. The factor and the natural duration are printed. With a start —
//! an ISO 8601 UTC instant or Unix seconds — the tape states its frames'
//! instants ([`tuile_tape::Clock`]), a second of sky for each second of
//! film; `none` leaves the film unlit by any hour.
//!
//! A waypoint's height may be `agl=<metres>`: over the ground, which the
//! command line then names. Every waypoint states one, and the terrain,
//! the level its tiles are read at, and how the camera follows the ground
//! ([`tuile_tape::follow`]) are options, each required and none defaulted:
//!
//! ```text
//! --terrain-url <layer.json>   quantized-mesh terrain
//! --terrain-level <n>          the level its tiles are read at
//! --lead-s <seconds>           how far ahead the ground is cleared
//! --smooth-s <seconds>         the smoothing of the height, each way
//! --clearance-m <metres>       the least height over the ground
//! --sample-s <seconds>         between two samples of the ground (a frame
//!                              if not given)
//! ```

use tuile_tape::follow::Follow;
use tuile_tape::waypoints::{Length, Waypoint, WaypointPath};
use tuile_tape::Tape;

use crate::terrain::TerrainGround;

const USAGE: &str = "usage: tuile-tape path <path> <seconds|natural> <fps> <fovy-deg> \
                     <start-utc|none> <waypoint> <waypoint> [<waypoint>...]\n  \
                     a waypoint is <lon>,<lat>,<height|agl=height>:<heading>,<pitch>[:<speed m/s>]\n  \
                     over a ground (agl=): --terrain-url <layer.json> --terrain-level <n> \
                     --lead-s <s> --smooth-s <s> --clearance-m <m> [--sample-s <s>]";

/// What a path over a ground is asked with.
#[derive(Debug, Default, PartialEq)]
struct Over {
    terrain_url: Option<String>,
    terrain_level: Option<u32>,
    lead_s: Option<f64>,
    smooth_s: Option<f64>,
    clearance_m: Option<f64>,
    sample_s: Option<f64>,
}

impl Over {
    /// The options out of `args`, and the other arguments left in order.
    fn take(args: &[String]) -> Result<(Self, Vec<String>), String> {
        let mut over = Self::default();
        let mut rest = Vec::new();
        let mut words = args.iter();
        while let Some(word) = words.next() {
            let Some(name) = word.strip_prefix("--") else {
                rest.push(word.clone());
                continue;
            };
            let (name, value) = match name.split_once('=') {
                Some((name, value)) => (name, value.to_owned()),
                None => (
                    name,
                    words
                        .next()
                        .ok_or_else(|| format!("--{name} needs a value"))?
                        .clone(),
                ),
            };
            let number = |v: &str| {
                v.parse::<f64>()
                    .map_err(|_| format!("--{name} is a number, not {v}"))
            };
            match name {
                "terrain-url" => over.terrain_url = Some(value),
                "terrain-level" => {
                    over.terrain_level = Some(
                        value
                            .parse()
                            .map_err(|_| format!("--terrain-level is a level, not {value}"))?,
                    )
                }
                "lead-s" => over.lead_s = Some(number(&value)?),
                "smooth-s" => over.smooth_s = Some(number(&value)?),
                "clearance-m" => over.clearance_m = Some(number(&value)?),
                "sample-s" => over.sample_s = Some(number(&value)?),
                other => return Err(format!("unknown option --{other}\n{USAGE}")),
            }
        }
        Ok((over, rest))
    }

    /// How the camera follows the ground: every value stated.
    fn follow(&self) -> Result<Follow, String> {
        Ok(Follow {
            lead_s: self.lead_s.ok_or_else(|| need("--lead-s"))?,
            smooth_s: self.smooth_s.ok_or_else(|| need("--smooth-s"))?,
            clearance_m: self.clearance_m.ok_or_else(|| need("--clearance-m"))?,
            sample_s: self.sample_s,
        })
    }

    /// How the camera follows the ground, and the ground: all stated.
    fn ground(&self) -> Result<(Follow, TerrainGround), String> {
        let follow = self.follow()?;
        let url = self
            .terrain_url
            .as_deref()
            .ok_or_else(|| need("--terrain-url"))?;
        let level = self.terrain_level.ok_or_else(|| need("--terrain-level"))?;
        Ok((follow, TerrainGround::open(url, level)?))
    }
}

/// The refusal of a path over a ground that lacks `what`.
fn need(what: &str) -> String {
    format!("a path over a ground needs {what}")
}

/// `args` are the arguments after the subcommand's name.
pub fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let (out, path, over) = parse(args)?;
    let plan = if path.waypoints.iter().any(|w| w.agl_m.is_some()) {
        let (follow, ground) = over.ground()?;
        path.plan_over(&ground, &follow)?
    } else {
        path.plan()?
    };
    let mut tape = Tape::recording(&out)?;
    if let Some(clock) = path.clock() {
        tape.set_clock(clock)?;
    }
    for camera in plan.cameras() {
        tape.push(camera);
    }
    let written = tape.finish()?;
    println!(
        "{out}: {written} frames, {} s at {} fps over {:.2} m; natural duration {} s, \
         speeds × {}",
        plan.duration_s(),
        path.fps,
        plan.length_m(),
        plan.natural_s(),
        plan.speed_scale()
    );
    Ok(())
}

/// The tape's path and the camera path the words state.
fn parse(args: &[String]) -> Result<(String, WaypointPath, Over), String> {
    let (over, args) = Over::take(args)?;
    if args.len() < 7 {
        return Err(USAGE.to_owned());
    }
    let number = |n: usize, what: &str| -> Result<f64, String> {
        args[n]
            .parse::<f64>()
            .map_err(|_| format!("{what} is not a number: {}", args[n]))
    };
    let start_utc = match args[4].as_str() {
        "none" => None,
        start => Some(
            tuile_tape::timelapse::parse_utc(start)
                .ok_or_else(|| format!("not an instant: {start}"))?,
        ),
    };
    let waypoints = args[5..]
        .iter()
        .map(|w| Waypoint::parse(w))
        .collect::<Result<Vec<_>, _>>()?;
    let path = WaypointPath {
        waypoints,
        length: Length::parse(&args[1])?,
        fps: number(2, "the frames a second")?,
        fovy_deg: number(3, "the field of view")?,
        start_utc,
    };
    path.check()?;
    Ok((args[0].clone(), path, over))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    /// The words, in order: the length in seconds or `natural`, the start
    /// an instant or `none`, then the waypoints.
    #[test]
    fn a_path_is_read_from_its_words() {
        let (out, p, _) = parse(&words(
            "p.mcap natural 30 60 2026-06-21T11:56:00Z \
             1,45,300:90,0:0 1.001,45,300:90,0:5 1.002,45.001,320:120,-10:0",
        ))
        .expect("parsed");
        assert_eq!(out, "p.mcap");
        assert_eq!(p.length, Length::Natural);
        assert_eq!((p.fps, p.fovy_deg), (30.0, 60.0));
        assert!(p.clock().is_some());
        assert_eq!(p.waypoints.len(), 3);
        let (_, p, _) = parse(&words(
            "p.mcap 12 30 45 none 1,45,300:90,0:1 1.001,45,300:90,0:1",
        ))
        .expect("parsed");
        assert_eq!((p.length, p.start_utc), (Length::Seconds(12.0), None));
        let (_, p, over) = parse(&words(
            "p.mcap 12 30 45 none --lead-s 6 --terrain-level=12 \
             1,45,agl=120:90,0:1 1.001,45,agl=150:90,0:1 --terrain-url https://t.test/layer.json",
        ))
        .expect("parsed");
        assert_eq!(p.waypoints[1].agl_m, Some(150.0));
        assert_eq!(
            (over.lead_s, over.terrain_level, over.terrain_url.as_deref()),
            (Some(6.0), Some(12), Some("https://t.test/layer.json"))
        );
        assert!(over.ground().is_err(), "the smoothing is missing");
        assert!(parse(&words("p.mcap 12 30 45 none --lead-s")).is_err());
        assert!(parse(&words("p.mcap 12 30 45 none --cruise 3")).is_err());
        // Planned with no ground, a height over the ground is refused.
        let (_, p, _) = parse(&words(
            "p.mcap 12 30 45 none 1,45,agl=120:90,0:1 1.001,45,agl=120:90,0:1",
        ))
        .expect("parsed");
        let refused = p.plan().err().expect("refused");
        assert!(
            refused.contains("needs a ground") && refused.contains("plan_over"),
            "{refused}"
        );
        for wrong in [
            "p.mcap 12 30 45 none 1,45,300:90,0:1",
            "p.mcap 12 30 45 yesterday 1,45,300:90,0:1 1.001,45,300:90,0:1",
            "p.mcap long 30 45 none 1,45,300:90,0:1 1.001,45,300:90,0:1",
            "p.mcap 12 30 45 none 1,45,300:90,0:1 1.001,45,300:90,0",
        ] {
            assert!(parse(&words(wrong)).is_err(), "{wrong}");
        }
    }

    /// A level relief, 800 m over its footprint and zero outside it.
    struct Plateau;

    impl tuile_terrain::Heights for Plateau {
        fn height(&self, lon_deg: f64, lat_deg: f64) -> f64 {
            let inside = (0.0..=2.0).contains(&lon_deg) && (44.0..=46.0).contains(&lat_deg);
            if inside {
                800.0
            } else {
                0.0
            }
        }
        fn footprint(&self) -> tuile_terrain::GeoRect {
            tuile_terrain::GeoRect::from_degrees(0.0, 44.0, 2.0, 46.0)
        }
    }

    /// The command's words, planned over a terrain source as `run` plans
    /// them (the source in memory instead of at a `layer.json`): every
    /// camera is the height asked over the ground under it.
    #[test]
    fn a_path_over_a_terrain_keeps_its_height_over_the_ground() {
        use glam::DVec3;
        use std::sync::Arc;
        use tuile_core::geo::ecef_to_geodetic;
        use tuile_tape::follow::Ground;

        let (_, path, over) = parse(&words(
            "p.mcap natural 30 45 none --lead-s 4 --smooth-s 2 --clearance-m 30 \
             1,45,agl=200:90,-5:0 1.01,45,agl=200:90,-5:60 1.02,45,agl=200:90,-5:0",
        ))
        .expect("parsed");
        let source = Arc::new(tuile_terrain::HeightfieldSource::new(Plateau, 12));
        let ground = TerrainGround::new(source, 12).expect("ground");
        let follow = over.follow().expect("the follow is stated");
        let plan = path.plan_over(&ground, &follow).expect("planned");
        let cameras = plan.cameras();
        assert!(cameras.len() > 30, "{} cameras", cameras.len());
        for (i, frame) in cameras.iter().enumerate() {
            let g = ecef_to_geodetic(DVec3::from_array(frame.position));
            let under = ground
                .height(g.lon.to_degrees(), g.lat.to_degrees())
                .expect("the ground under the camera");
            let agl = g.height - under;
            assert!(
                (agl - 200.0).abs() < 1.0,
                "camera {i}: {agl:.2} m over the ground, 200 asked"
            );
        }
    }
}
