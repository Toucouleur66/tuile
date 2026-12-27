// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The person's sea, switched, stated and followed: what of `crate::sea`
//! needs the application. One for every viewer: a window, a page, a phone,
//! a shell off screen.

use std::time::Duration;

use tuile_sea::SeaField;

use super::App;
use crate::sea::{Eye, Mask, OwnSea, Sea, SeaShown, Water};

/// The diagnostic views a sea is drawn in: the picture, and the imagery as
/// sampled ([`super::DIAGNOSTICS`]).
const PICTURE: usize = 0;
const UNLIT: usize = 1;

impl App {
    /// The sea this frame draws: the host's where it states one, else the
    /// viewer's own, else none.
    pub(super) fn sea_drawn(&self) -> Option<&SeaField> {
        crate::sea::drawn(self.sea.as_ref(), self.own_sea.as_ref())
    }

    /// Carries out the person's choice, from wherever it was made: the menu,
    /// a settings page, a link, a page's script, a key.
    pub(super) fn switch_the_sea(&mut self, sea: Sea) {
        if self.views.sea != sea {
            self.views.sea = sea;
            // Another state is another sea, stated anew by the next frame.
            self.own_sea = None;
            tracing::info!(sea = sea.name(), "sea switched");
        }
        // Kept even when unchanged, as the lighting is.
        if self.keeps_choices {
            crate::shell::keep_sea(sea);
        }
    }

    /// States the viewer's own sea for this frame, `dt` on — or none, where
    /// the person has it off or the host states its own.
    pub(super) fn keep_the_sea(&mut self, dt: Duration) {
        if self.sea.is_some() || !self.views.sea.is_on() {
            self.own_sea = None;
            return;
        }
        let eye = Eye::of(&self.controller.camera, self.viewport().1);
        let water = self.draws_a_sea().then_some(self.water.nearest).flatten();
        match self.own_sea.as_mut() {
            Some(sea) => sea.step(dt.as_secs_f64(), eye, water),
            None => self.own_sea = Some(OwnSea::new(self.views.sea, eye)),
        }
    }

    /// Whether the view drawn shows a sea at all: a diagnostic view colours
    /// the ground by something else.
    fn draws_a_sea(&self) -> bool {
        matches!(self.views.diagnostic, PICTURE | UNLIT)
    }

    /// The sun the ground is drawn under: the scene's — but, over ground
    /// that is not lit, a clear day's for the viewer's own sea, which the
    /// imagery as sampled is ([`OwnSea::daylight`]). Nothing else reads it
    /// there.
    pub(super) fn sun_over_the_ground(&self) -> tuile_atmosphere::Sun {
        let unlit = match self.views.diagnostic {
            PICTURE => !self.views.lighting.is_on(),
            view => view == UNLIT,
        };
        match &self.own_sea {
            Some(sea) if unlit && self.shadows.is_none() => {
                tuile_atmosphere::Sun::from_direction(sea.daylight())
            }
            _ => self.sun,
        }
    }

    /// Whether the terrain drawn says where the water is.
    fn mask_here(&self) -> Mask {
        Mask::of(self.water.stated, !self.loading_now())
    }

    /// Says, once each time the sea is switched on, that there is none to
    /// draw: a terrain without a water mask.
    pub(super) fn tell_of_no_water(&mut self) {
        let mask = self.mask_here();
        if self.own_sea.as_mut().is_some_and(|sea| sea.untold(mask)) {
            self.say(crate::sea::NO_WATER_MASK);
        }
    }

    /// The person's sea, for a status line.
    #[cfg_attr(not(feature = "offscreen"), allow(dead_code))]
    pub(crate) fn sea_shown(&self) -> SeaShown {
        match (&self.own_sea, self.mask_here()) {
            (Some(_), Mask::Absent) => SeaShown::NoWaterMask,
            _ if self.views.sea.is_on() => SeaShown::On,
            _ => SeaShown::Off,
        }
    }

    /// Whether a moving sea is the only reason for a new picture.
    #[cfg_attr(not(feature = "offscreen"), allow(dead_code))]
    pub(crate) fn waves_only(&self) -> bool {
        self.waves_only
    }
}

/// What the ground `drawn` says of water, seen from the eye.
pub(super) fn water_of(
    drawn: &tuile_wgpu::Drawn<'_>,
    controller: &tuile_camera::CameraController,
    aspect: f64,
) -> Water {
    let camera = &controller.camera;
    let tiles = || drawn.exact.iter().chain(drawn.fallback.iter());
    let watery = tiles()
        .filter(|tile| tile.has_water())
        .map(|tile| tile.bounding_sphere_from(camera.position));
    // From the middle of the picture to its corner.
    let up = (camera.fovy * 0.5).tan();
    let corner = (up * aspect.hypot(1.0)).atan();
    let height = tuile_core::geo::ecef_to_geodetic(camera.position).height;
    let above = height.min(controller.height_above_ground());
    Water {
        nearest: crate::sea::water_ahead(watery, camera.direction, corner, above),
        stated: tiles()
            .map(|tile| tile.has_water_mask())
            .reduce(|any, one| any || one),
    }
}
