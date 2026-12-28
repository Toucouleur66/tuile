// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! `camera.clear`: the eye held above the ground, worked out once, before
//! anything is played or baked.
//!
//! The ground is the terrain source's, read at the level the document
//! states along the eye's own path — never what a renderer has loaded. A
//! host asks which places ([`ResolvedScene::ground_wanted`]), reads them,
//! and gives them back ([`ResolvedScene::over_ground`]). The scene then
//! holds how far the eye is raised at each second of picture: a continuous
//! function between two cuts, the same for a window, a page and a film, and
//! no finer relief that arrives later changes it.
//!
//! The path is read at even steps, four or more to each post of the relief
//! passed over: between two posts the ground is a slope, so what a step can
//! miss is the tip of a ridge, by an eighth of a post times its slope. Each step is raised to what
//! it and its two neighbours need, and the raise runs straight from one step
//! to the next: it is at least what either end of the step needs. With
//! `smooth_s` it is the smooth curve never under that one
//! (`tuile_camera::path::envelope`): it rises before a ridge and comes down
//! after it.

use tuile_camera::path::envelope;

use crate::compile::ResolvedScene;

/// Posts along the side of a terrain tile: the spacing of a level's heights
/// is a tile's side over this.
const POSTS_A_TILE: f64 = 64.0;
/// Metres of a tile's side at level 0 of the geographic tiling: half a
/// meridian, `π · 6 378 137`.
const LEVEL_ZERO_M: f64 = 20_037_508.342_789_244;
/// Higher than any ground of the Earth over the ellipsoid: an eye above it,
/// by its clearance, asks nothing of the ground.
const ABOVE_ALL_GROUND_M: f64 = 9_000.0;
/// Steps of the path for each post passed over.
const STEPS_A_POST: f64 = 4.0;
/// The first division of a stretch between two cuts.
const FEWEST_STEPS: usize = 64;
/// The finest: a stretch divided so and still passing over more
/// is raised between two steps to what the higher one needs.
const MOST_STEPS: usize = 1 << 15;

/// The ground a scene's clearance reads.
#[derive(Debug, Clone, PartialEq)]
pub struct GroundWanted {
    /// The level of the terrain source it is read at (`camera.clear.level`),
    /// or the deepest it has there.
    pub level: u32,
    /// Longitude and latitude, degrees, of each place, in the path's order.
    pub places: Vec<[f64; 2]>,
}

/// A view asked of a scene whose camera states a clearance, before the scene
/// was given the ground it is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("/camera/clear: the camera is held over its ground, and the scene was not given it: read the places of `ground_wanted`, then call `over_ground`")]
pub struct GroundNotGiven;

/// Ground the terrain source did not give, where the eye passes.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[error("the ground at {lon}, {lat}, under the eye at {shown_s} s, is not known, and the scene states a clearance over it")]
pub struct GroundUnknown {
    pub shown_s: f64,
    pub lon: f64,
    pub lat: f64,
}

/// How far the eye is raised along the film.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Lift {
    stretches: Vec<Stretch>,
}

/// The raise between two cuts, metres at even steps.
#[derive(Debug, Clone, PartialEq)]
struct Stretch {
    from_s: f64,
    step_s: f64,
    metres: Vec<f64>,
}

impl Stretch {
    fn at(&self, shown_s: f64) -> f64 {
        let last = self.metres.len().saturating_sub(1);
        let along = ((shown_s - self.from_s) / self.step_s).clamp(0.0, last as f64);
        let i = (along as usize).min(last.saturating_sub(1));
        match (self.metres.get(i), self.metres.get(i + 1)) {
            (Some(a), Some(b)) => a + (b - a) * (along - i as f64),
            (Some(a), None) => *a,
            _ => 0.0,
        }
    }
}

impl Lift {
    /// Metres the eye is raised at a second of picture.
    pub(crate) fn at(&self, shown_s: f64) -> f64 {
        self.stretches
            .iter()
            .rev()
            .find(|stretch| stretch.from_s <= shown_s)
            .or(self.stretches.first())
            .map_or(0.0, |stretch| stretch.at(shown_s))
    }
}

/// The eye's path between two cuts: `lon`, `lat` and height at even steps.
struct Path {
    from_s: f64,
    step_s: f64,
    eyes: Vec<crate::Place>,
}

impl ResolvedScene {
    /// The ground the scene's clearance is over; `None` for a scene that
    /// states none, or was given it.
    pub fn ground_wanted(&self) -> Option<GroundWanted> {
        if self.lift.is_some() {
            return None;
        }
        let clear = self.camera.as_ref()?.clear?;
        let places = self
            .eye_paths(clear.level)
            .iter()
            .flat_map(|path| &path.eyes)
            .filter(|eye| asks(eye, clear.clearance_m))
            .map(|eye| [eye.lon, eye.lat])
            .collect();
        Some(GroundWanted {
            level: clear.level,
            places,
        })
    }

    /// The scene over its ground: `heights`, metres above the ellipsoid, one
    /// for each place of [`Self::ground_wanted`], in order. Its views are
    /// from here on the raised ones. A scene that wants no ground is
    /// returned as it is.
    pub fn over_ground(mut self, heights: &[Option<f64>]) -> Result<Self, GroundUnknown> {
        let wanted = self.camera.as_ref().and_then(|camera| camera.clear);
        let (Some(clear), None) = (wanted, &self.lift) else {
            return Ok(self);
        };
        let mut heights = heights.iter().copied();
        let mut stretches = Vec::new();
        for path in self.eye_paths(clear.level) {
            let mut needed = Vec::with_capacity(path.eyes.len());
            for (i, eye) in path.eyes.iter().enumerate() {
                needed.push(if asks(eye, clear.clearance_m) {
                    let Some(ground) = heights.next().flatten() else {
                        return Err(GroundUnknown {
                            shown_s: path.from_s + i as f64 * path.step_s,
                            lon: eye.lon,
                            lat: eye.lat,
                        });
                    };
                    (ground + clear.clearance_m - eye.height_m).max(0.0)
                } else {
                    0.0
                });
            }
            let raised = with_neighbours(&needed);
            stretches.push(Stretch {
                from_s: path.from_s,
                step_s: path.step_s,
                metres: match clear.smooth_s {
                    Some(smooth_s) => envelope(&raised, path.step_s, smooth_s),
                    None => raised,
                },
            });
        }
        self.lift = Some(Lift { stretches });
        Ok(self)
    }

    /// The eye's path, a stretch from each cut to the next.
    fn eye_paths(&self, level: u32) -> Vec<Path> {
        let Some(camera) = &self.camera else {
            return Vec::new();
        };
        let spans = camera.spans();
        let step_m = LEVEL_ZERO_M / 2f64.powi(level as i32) / POSTS_A_TILE / STEPS_A_POST;
        let mut paths = Vec::new();
        let mut from = 0;
        for (i, span) in spans.iter().enumerate() {
            // A span that hands over by a blend goes on into the next.
            if camera.blend_into(i + 1).is_some() && i + 1 < spans.len() {
                continue;
            }
            let (Some(first), Some(end_s)) = (spans.get(from), span.end_s) else {
                break;
            };
            // A stretch that lasts no time has no path.
            if end_s <= first.start_s {
                from = i + 1;
                continue;
            }
            // Up to the last instant of the span: at its end the picture is
            // already the next one's.
            let eye = |shown_s: f64| self.eye_before(i, shown_s);
            paths.extend(path(first.start_s, end_s, step_m, &eye));
            from = i + 1;
        }
        paths
    }
}

fn asks(eye: &crate::Place, clearance_m: f64) -> bool {
    eye.height_m < ABOVE_ALL_GROUND_M + clearance_m
}

/// The path from `from_s` to `to_s`, divided in two until no step passes
/// over more than `step_m`.
fn path(
    from_s: f64,
    to_s: f64,
    step_m: f64,
    eye: &dyn Fn(f64) -> Option<crate::Place>,
) -> Option<Path> {
    let mut steps = FEWEST_STEPS;
    loop {
        let step_s = (to_s - from_s) / steps as f64;
        let eyes: Vec<crate::Place> = (0..=steps)
            .map(|i| {
                eye(if i == steps {
                    to_s
                } else {
                    from_s + step_s * i as f64
                })
            })
            .collect::<Option<_>>()?;
        let on_the_map = |place: &crate::Place| {
            crate::camera::ecef(crate::Place {
                height_m: 0.0,
                ..*place
            })
        };
        let close = eyes.windows(2).all(|pair| match pair {
            [a, b] => on_the_map(a).distance(on_the_map(b)) <= step_m,
            _ => true,
        });
        if close || steps >= MOST_STEPS {
            return Some(Path {
                from_s,
                step_s,
                eyes,
            });
        }
        steps *= 2;
    }
}

/// Each value raised to its neighbours'.
fn with_neighbours(values: &[f64]) -> Vec<f64> {
    (0..values.len())
        .map(|i| {
            values
                .iter()
                .skip(i.saturating_sub(1))
                .take(if i == 0 { 2 } else { 3 })
                .fold(0.0, |high: f64, x| high.max(*x))
        })
        .collect()
}
