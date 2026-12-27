// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What a phone's settings page and the viewer's menu both switch, kept one.
//!
//! A choice made in the menu is written to the page (`crate::shell`'s
//! `keep_*`), which the next launch reads first. A choice made on the page
//! while the viewer was away is taken up as the viewer comes back: the page
//! is read as it leaves and again as it returns, and only what changed in
//! between is carried out — so a session started by a flag that says
//! otherwise than the page is not turned back by merely leaving it. No page,
//! no change: a desktop, a browser, Android.

use crate::host::{Host, Machine};
use crate::lighting::Lighting;
use crate::steer::Command;

/// The page's switches, as last read; `None` for one never touched.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct Page {
    lighting: Option<Lighting>,
    compression: Option<tuile_wgpu::ImageryCompression>,
}

impl Page {
    pub(super) fn read() -> Self {
        Self::of(&Machine)
    }

    fn of(host: &dyn Host) -> Self {
        let said = |key| host.setting(key).filter(|v| !v.trim().is_empty());
        Self {
            lighting: said(crate::host::LIGHTING_KEY).and_then(|v| Lighting::named(&v).ok()),
            compression: said(crate::host::IMAGERY_COMPRESSION_KEY)
                .and_then(|v| tuile_wgpu::compression_named(&v).ok()),
        }
    }

    /// What the person changed on the page since it read `before`.
    fn changes(&self, before: &Self) -> Vec<Command> {
        let lighting = self
            .lighting
            .filter(|_| self.lighting != before.lighting)
            .map(Command::Lighting);
        let compression = self
            .compression
            .filter(|_| self.compression != before.compression)
            .map(Command::Compression);
        lighting.into_iter().chain(compression).collect()
    }
}

impl super::App {
    /// Carries out what was changed on the settings page while the viewer
    /// was away.
    pub(super) fn follow_the_settings_page(&mut self) {
        let now = Page::read();
        let before = std::mem::replace(&mut self.page, now);
        for command in now.changes(&before) {
            self.apply(command);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A phone whose settings page holds these.
    struct Phone(HashMap<&'static str, &'static str>);

    impl Host for Phone {
        fn var(&self, _name: &str) -> Option<String> {
            None
        }
        fn read(&self, _path: &std::path::Path) -> std::io::Result<String> {
            Err(std::io::ErrorKind::NotFound.into())
        }
        fn is_macos(&self) -> bool {
            true
        }
        fn setting(&self, key: &str) -> Option<String> {
            self.0.get(key).map(|v| (*v).to_owned())
        }
    }

    fn page(values: &[(&'static str, &'static str)]) -> Page {
        Page::of(&Phone(values.iter().copied().collect()))
    }

    /// **What changed on the page while away is carried out, and nothing
    /// else**: an untouched page, or one that already disagreed with the
    /// session, asks for nothing.
    #[test]
    fn only_what_changed_on_the_page_is_carried_out() {
        let dark = page(&[("lighting", "0"), ("imagery_compression", "off")]);
        let lit = page(&[("lighting", "1"), ("imagery_compression", "off")]);
        let both = page(&[("lighting", "1"), ("imagery_compression", "auto")]);
        let untouched = page(&[]);
        assert_eq!(dark.changes(&dark), []);
        assert_eq!(untouched.changes(&dark), []);
        assert_eq!(lit.changes(&dark), [Command::Lighting(Lighting::On)]);
        assert_eq!(dark.changes(&lit), [Command::Lighting(Lighting::Off)]);
        assert_eq!(
            lit.changes(&untouched).len(),
            2,
            "touched for the first time"
        );
        let auto = Command::Compression(tuile_wgpu::ImageryCompression::Auto);
        assert_eq!(both.changes(&lit), [auto]);
        assert_eq!(page(&[("lighting", "dim")]), untouched, "unreadable");
    }
}
