// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The extensions a host was built with, and the uses it makes of them.

use std::sync::Arc;

use crate::{Extension, Instance, Manifest, Params, Refusal, Setup, Textures};

/// One use of an extension: what a layer of a scene states of it.
#[derive(Clone)]
pub struct Used {
    pub extension: Arc<dyn Extension>,
    /// Its parameters, held to the declaration when the use is registered.
    pub with: Params,
}

/// The uses of a host, checked, in the order they are drawn.
#[derive(Clone, Default)]
pub struct Registry(Vec<Used>);

impl Registry {
    /// Held to every rule of the contract, or refused naming the extension:
    /// its declarations, a prefix that is its own, its parameters.
    pub fn of(uses: Vec<Used>) -> Result<Self, Refusal> {
        for (i, used) in uses.iter().enumerate() {
            let manifest = used.extension.manifest();
            manifest.check()?;
            let clashes = |other: &&Used| {
                let other = other.extension.manifest();
                (other.prefix == manifest.prefix || other.id == manifest.id) && other != manifest
            };
            if let Some(other) = uses[..i].iter().find(clashes) {
                return Err(Refusal(format!(
                    "extension `{}` takes the names of `{}`",
                    manifest.id,
                    other.extension.manifest().id
                )));
            }
        }
        let checked = uses.into_iter().map(|used| {
            let manifest = used.extension.manifest();
            let with = used
                .with
                .checked(&manifest.params)
                .map_err(|why| Refusal(format!("extension `{}`: {why}", manifest.id)))?;
            Ok(Used { with, ..used })
        });
        checked.collect::<Result<_, _>>().map(Self)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn uses(&self) -> &[Used] {
        &self.0
    }

    pub fn manifests(&self) -> impl Iterator<Item = &Manifest> {
        self.0.iter().map(|used| used.extension.manifest())
    }
}

impl Used {
    /// The instance, and the texels of the textures it declared.
    pub fn instance(&self) -> Result<(Box<dyn Instance>, Textures), Refusal> {
        let manifest = self.extension.manifest();
        let named = |why: Refusal| Refusal(format!("extension `{}`: {why}", manifest.id));
        let mut textures = Textures::default();
        let mut setup = Setup {
            params: &self.with,
            textures: &mut textures,
        };
        let instance = self.extension.instance(&mut setup).map_err(named)?;
        let declared = manifest.pass.as_ref().map_or(&[][..], |p| &p.textures);
        textures.check(declared).map_err(named)?;
        Ok((instance, textures))
    }
}
