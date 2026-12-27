// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What a film asks of a device. A device that has less is refused, never
//! given a coarser film: the same film is the same picture on every card.

use crate::{FilmGpuError, Settings, SHADOW_SIDE};

impl Settings {
    /// Whether a device of these `limits` draws this film whole. Asked
    /// before [`crate::FilmGpu::new`], which takes the answer as given: the
    /// device itself then refuses what is past its limits.
    pub fn fits(&self, limits: &wgpu::Limits) -> Result<(), FilmGpuError> {
        let side = limits.max_texture_dimension_2d;
        if self.look.shadow > 0.0 && side < SHADOW_SIDE {
            return Err(FilmGpuError::ShadowMapTooLarge(SHADOW_SIDE, side));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuile_film::Look;

    fn film(shadow: f32) -> Settings {
        Settings {
            width: 640,
            height: 360,
            supersample: 2,
            look: Look {
                shadow,
                ..Look::default()
            },
        }
    }

    fn device(side: u32) -> wgpu::Limits {
        wgpu::Limits {
            max_texture_dimension_2d: side,
            ..wgpu::Limits::default()
        }
    }

    /// A device whose textures are smaller than the sun's map is refused,
    /// by what it lacks; it is not lit by a coarser map in silence.
    #[test]
    fn a_device_too_small_for_the_suns_map_is_refused() {
        let refused = film(1.0).fits(&device(SHADOW_SIDE - 1));
        let why = refused.expect_err("refused").to_string();
        assert!(why.contains("4096") && why.contains("4095"), "{why}");
        assert!(film(1.0).fits(&device(SHADOW_SIDE)).is_ok());
    }

    /// A look without shadows draws no map, and asks for none.
    #[test]
    fn a_film_without_shadows_asks_for_no_map() {
        assert!(film(0.0).fits(&device(2048)).is_ok());
    }
}
