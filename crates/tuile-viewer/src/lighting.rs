// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Whether the ground is lit: the viewer's setting, **off by default**.
//!
//! Off, the ground is the imagery exactly as sampled — no sun shading the
//! slopes, no air between the eye and the ground. On, it is the physical
//! picture the film draws: the ground lit by the sun and the Moon where it is,
//! and seen through the air (`ground_seen`, a ray-march of the air at every
//! fragment). The sky is drawn either way.
//!
//! Off by default because the lit ground is most of the GPU's work at rest:
//! on a converged view at 2348 m, 2400×1436 px with MSAA×4, the lit ground
//! ran at 20.6 fps, 32.8 ms of GPU a frame (the GPU full), and the same view
//! unlit at 61 fps, 8.5 ms. The viewers are where the tiles are looked at;
//! the light is a choice a person makes, kept between sessions.
//!
//! Only the viewers choose. The renderer's own default, the film, the
//! headless runner (`crate::control`) and every golden picture stay lit.
//!
//! The setting itself is the renderer's (`tuile_wgpu::Lighting`, with the
//! shader's parameters, `tuile_wgpu::ground_params`, and the frame's sun,
//! `tuile_wgpu::SceneLight`): every
//! host that draws the globe reads it the same way.
//!
//! Every viewer reads it the same way: what was said for this session (the
//! `--lighting` flag, a page's `lighting` option, the phone's settings page),
//! else the person's last choice (the menu, `tuile://view?lighting=on`), else
//! off. The diagnostic views are untouched: `unlit` is the same picture as
//! lighting off, and the others draw what they always drew.

pub use tuile_wgpu::Lighting;

/// The lighting a session opens with: what was said for it, else what the
/// person last chose (`kept`), else off.
pub(crate) fn chosen(said: Option<Lighting>, kept: impl FnOnce() -> Option<Lighting>) -> Lighting {
    said.or_else(kept).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **Off unless a person asks**: the viewers' default.
    #[test]
    fn the_default_is_off() {
        assert_eq!(Lighting::default(), Lighting::Off);
        assert!(!Lighting::default().is_on());
        assert_eq!(chosen(None, || None), Lighting::Off);
    }

    /// What was said wins over the kept choice, the kept choice over the
    /// default.
    #[test]
    fn said_then_kept_then_off() {
        assert_eq!(chosen(None, || Some(Lighting::On)), Lighting::On);
        assert_eq!(
            chosen(Some(Lighting::Off), || Some(Lighting::On)),
            Lighting::Off
        );
        assert_eq!(chosen(Some(Lighting::On), || None), Lighting::On);
    }
}
