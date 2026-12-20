// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Watching the camera between frames, so "it feels jerky" becomes a number.
//!
//! Two instruments, and neither costs anything until it has something to say.
//! One measures how evenly the eye is moving; the other shouts when the view
//! turns further in a single frame than any easing could produce.

use super::App;
use glam::DVec3;

/// What the previous frame did, so this one can be compared against it.
///
/// A jerk is not a large movement — a fast gesture moves far every frame and is
/// perfectly smooth. It is one frame moving much further than its neighbours,
/// so every field here exists to make that comparison possible.
pub(super) struct Pacing {
    /// The top of the previous frame, and the only number the easing is allowed
    /// to depend on. See [`tuile_camera::CameraController::advance`].
    pub(super) last_frame: web_time::Instant,
    /// How far the camera moved last frame, and how long that frame took.
    pub(super) last_step: Option<f64>,
    pub(super) last_seconds: f64,
    /// Frames counted when the status line last spoke, so the rate it prints is
    /// the rate over that second rather than over the whole session.
    pub(super) frames_at_last_log: u64,
    /// Heading of the rendered camera last frame, for the sudden-turn watch.
    pub(super) last_heading: Option<f64>,
    /// The rendered camera last frame. A camera a host drives is set with
    /// its target, so it is never apart from it; it is moving when it is
    /// apart from where it was drawn a frame ago.
    pub(super) last_camera: Option<tuile_camera::GlobeCamera>,
    /// The clock of what the host stated last frame — its sea's time — so
    /// a frame that moves it counts as a change on screen even with the eye
    /// and every tile still.
    pub(super) last_stated: StatedClocks,
}

/// The time of the host's sea, `None` where it states none.
pub(super) type StatedClocks = Option<f64>;

/// Whether two cameras differ by more than easing residue: a millimetre
/// of position, or a direction or up that is not the same vector.
pub(super) fn apart(a: &tuile_camera::GlobeCamera, b: &tuile_camera::GlobeCamera) -> bool {
    (a.position - b.position).length() > 1e-3
        || a.direction.dot(b.direction) < 1.0 - 1e-12
        || a.up.dot(b.up) < 1.0 - 1e-12
}

/// Whether the eye is moving this frame: eased towards a target it has
/// not reached, or — a driven camera, which has no such target — drawn
/// somewhere else than it was a frame ago.
pub(super) fn eye_moving(
    camera: &tuile_camera::GlobeCamera,
    target: &tuile_camera::GlobeCamera,
    last: Option<&tuile_camera::GlobeCamera>,
) -> bool {
    apart(camera, target) || last.is_some_and(|last| apart(camera, last))
}

/// The watchdogs: things that are wrong rather than things that are slow.
pub(super) struct Watch {
    /// Ground the traversal asked for and nothing drew: see [`GroundWatch`].
    pub(super) ground: GroundWatch,
    /// The server's traversal count at the previous line, and how many
    /// consecutive lines it has failed to move while the camera did — which is
    /// how a server that has stopped is told from one with nothing to do.
    pub(super) last_traversals: u64,
    pub(super) last_altitude: Option<f64>,
    pub(super) silent_passes: u32,
    pub(super) last_log: web_time::Instant,
}

impl App {
    /// Watches the *rendered* camera between frames and reports any sudden turn.
    ///
    /// The per-wheel log measures the target, and the target is provably steady:
    /// its heading did not move by a hundredth of a degree over thirteen hundred
    /// wheel events. So whatever turns, turns somewhere else — either in the
    /// eased camera the target feeds, or not in the camera at all. This is the
    /// instrument that tells those apart, and it costs nothing until it fires.
    /// How evenly the eye is actually moving, as a ratio against the frame
    /// before.
    ///
    /// Distance alone says nothing — a fast gesture moves far every frame and is
    /// perfectly smooth. A *jerk* is one frame moving much further than its
    /// neighbours, so the quantity to watch is the ratio, normalised by how much
    /// longer this frame was: a frame that took twice as long is *supposed* to
    /// move twice as far, and counting that as a jerk would report the fix as
    /// the fault.
    ///
    /// One is perfect pacing. Two means a frame moved the eye twice as far as it
    /// should have, and that is what the eye sees.
    pub(super) fn record_the_pacing(&mut self, before: DVec3, dt: std::time::Duration) {
        let step = (self.controller.camera.position - before).length();
        let seconds = dt.as_secs_f64();
        if let Some(last) = self.pacing.last_step {
            // Only while the camera is actually moving: at rest the step is a
            // few microns of easing residue, and the ratio between two of those
            // is noise that would drown every real reading.
            const MOVING_METRES: f64 = 1.0e-3;
            if last > MOVING_METRES && seconds > 0.0 {
                let expected = last * (seconds / self.pacing.last_seconds.max(1.0e-6));
                if expected > MOVING_METRES {
                    tuile_core::metrics::metrics()
                        .worst_camera_step
                        .record(step / expected);
                }
            }
        }
        self.pacing.last_step = Some(step);
        self.pacing.last_seconds = seconds;
    }

    pub(super) fn watch_for_a_sudden_turn(&mut self) {
        /// A frame-to-frame turn no easing should ever produce.
        const SUDDEN_DEGREES: f64 = 2.0;
        let now = self.controller.camera;
        let heading = now.heading().to_degrees();
        if let Some(was) = self.pacing.last_heading {
            let turn = {
                let d = (heading - was).abs();
                d.min(360.0 - d)
            };
            if turn > SUDDEN_DEGREES {
                let g = tuile_core::geo::ecef_to_geodetic(now.position);
                tracing::warn!(
                    "SUDDEN TURN {turn:.1} deg in one frame | heading {was:.2} -> \
                     {heading:.2} | pitch {:.2} | alt {:.0} m | pos {:.5},{:.5}",
                    now.pitch().to_degrees(),
                    g.height,
                    g.lat.to_degrees(),
                    g.lon.to_degrees(),
                );
            }
        }
        self.pacing.last_heading = Some(heading);
    }
}

/// What one frame's resolution says about the ground, on a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GroundNote {
    /// Nothing new to say.
    Same,
    /// Selected ground is drawn by nothing: the clear colour where it should
    /// be — or the shell's flat colour where tiles stood a frame before.
    Holes,
    /// The holes are gone.
    Cleared,
}

/// Watches the ground the traversal asked for and nothing could draw.
///
/// Only on a change, because a per-frame warning during a hole buries its
/// own onset.
#[derive(Debug, Default)]
pub(super) struct GroundWatch {
    /// Whether the previous frame had holes.
    had_holes: bool,
    /// Whether any selected ground has been drawn yet: until then the
    /// picture is the launch's.
    drawn_once: bool,
}

impl GroundWatch {
    /// Reads one drawn frame's resolution. `shell` says whether the
    /// whole-planet shell was drawn behind it.
    pub(super) fn see(&mut self, resolution: &tuile_wgpu::Resolution, shell: bool) -> GroundNote {
        // The launch: nothing of the ground has been drawn yet, and the
        // shell covers the whole planet — the picture a page opens on,
        // under its loading indicator, and the one a desktop holds its
        // window shut over. Ground drawn by nothing then is no patch among
        // imagery: there is no imagery yet. It ends at the first frame that
        // draws any selected ground; without the shell it is the clear
        // colour, and black.
        if !self.drawn_once {
            if resolution.exact + resolution.coarser == 0 {
                if shell {
                    return GroundNote::Same;
                }
            } else {
                self.drawn_once = true;
            }
        }
        let holes = resolution.has_holes();
        if holes == self.had_holes {
            return GroundNote::Same;
        }
        self.had_holes = holes;
        if holes {
            GroundNote::Holes
        } else {
            GroundNote::Cleared
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuile_camera::GlobeCamera;

    fn camera(x: f64) -> GlobeCamera {
        GlobeCamera::look_at(
            DVec3::new(x, 0.0, 7_000_000.0),
            DVec3::ZERO,
            DVec3::Z,
            60f64.to_radians(),
        )
    }

    #[test]
    fn a_driven_camera_is_moving_when_it_is_drawn_somewhere_else_than_last_frame() {
        let here = camera(0.0);
        // Driven: camera and target are one pose. Still, it moved since
        // last frame.
        assert!(eye_moving(&here, &here, Some(&camera(5.0))));
        // Held on one pose frame after frame: at rest.
        assert!(!eye_moving(&here, &here, Some(&here)));
        // The first frame has nothing to compare against: at rest unless
        // the easing says otherwise.
        assert!(!eye_moving(&here, &here, None));
        assert!(eye_moving(&here, &camera(5.0), None));
    }

    #[test]
    fn apart_ignores_easing_residue() {
        let a = camera(0.0);
        let mut b = a;
        b.position.x += 1e-4;
        assert!(!apart(&a, &b));
        b.position.x += 1e-2;
        assert!(apart(&a, &b));
    }

    use tuile_wgpu::Resolution;

    fn frame(exact: usize, coarser: usize, lost: usize) -> Resolution {
        Resolution {
            exact,
            coarser,
            lost,
            ..Resolution::default()
        }
    }

    /// The launch, as a page opens on it: the first draw sets select the
    /// roots before any tile has arrived — nothing of the ground has been
    /// drawn yet, the shell covers the whole planet and the loading
    /// indicator turns over it — then the roots arrive and cover the view.
    /// No frame of it has ground drawn by nothing where tiles could be:
    /// the picture is the shell, whole. A camera simulator on tuile
    /// e4585ee7 reported 22 frames of it as `BLACK GROUND`.
    #[test]
    fn the_launch_under_the_shell_is_not_a_hole() {
        let mut w = GroundWatch::default();
        let mut notes = Vec::new();
        for _ in 0..9 {
            notes.push(w.see(&frame(0, 0, 0), true));
        }
        for _ in 0..22 {
            notes.push(w.see(&frame(0, 0, 2), true));
        }
        for _ in 0..30 {
            notes.push(w.see(&frame(2, 0, 0), true));
        }
        assert!(
            notes.iter().all(|n| *n == GroundNote::Same),
            "the launch was reported as holes: {notes:?}"
        );
    }

    /// Without the shell the same launch is the clear colour: black.
    #[test]
    fn the_launch_without_the_shell_is_black() {
        let mut w = GroundWatch::default();
        assert_eq!(w.see(&frame(0, 0, 2), false), GroundNote::Holes);
        assert_eq!(w.see(&frame(2, 0, 0), false), GroundNote::Cleared);
    }

    /// Once ground has been drawn, selected ground drawn by nothing is a
    /// hole, shell or not: a flat patch among imagery.
    #[test]
    fn after_the_first_ground_a_lost_tile_is_a_hole() {
        let mut w = GroundWatch::default();
        assert_eq!(w.see(&frame(4, 0, 0), true), GroundNote::Same);
        assert_eq!(w.see(&frame(3, 0, 1), true), GroundNote::Holes);
        assert_eq!(w.see(&frame(3, 0, 1), true), GroundNote::Same);
        assert_eq!(w.see(&frame(4, 0, 0), true), GroundNote::Cleared);
    }

    /// The first ground arriving beside ground still lost — one root in,
    /// the other not — is a patch of shell among imagery: a hole.
    #[test]
    fn a_partial_first_picture_is_a_hole() {
        let mut w = GroundWatch::default();
        assert_eq!(w.see(&frame(0, 0, 2), true), GroundNote::Same);
        assert_eq!(w.see(&frame(1, 0, 1), true), GroundNote::Holes);
        assert_eq!(w.see(&frame(2, 0, 0), true), GroundNote::Cleared);
    }
}
