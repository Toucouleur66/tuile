// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The textures a pass reads: declared, made by the engine, weighed here.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::Refusal;

/// How many textures a pass reads at the most: the engine keeps its own
/// within the sixteen a stage has at the least.
pub const MOST_TEXTURES: usize = 4;

/// The widest side every backend takes: of a picture, and of a volume.
const WIDEST: u32 = 2048;
const DEEPEST: u32 = 256;

/// A texel, of the formats every backend filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextureFormat {
    Rgba8Unorm,
    R8Unorm,
    Rgba16Float,
}

impl TextureFormat {
    pub fn texel_bytes(self) -> u32 {
        match self {
            Self::R8Unorm => 1,
            Self::Rgba8Unorm => 4,
            Self::Rgba16Float => 8,
        }
    }
}

/// What a coordinate past the texture's edge reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Wrap {
    #[default]
    Clamp,
    Repeat,
}

/// A picture, or a volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextureSize {
    D2([u32; 2]),
    D3([u32; 3]),
}

impl TextureSize {
    /// Width, height and depth.
    pub fn extent(self) -> [u32; 3] {
        match self {
            Self::D2([w, h]) => [w, h, 1],
            Self::D3(sides) => sides,
        }
    }

    pub fn at_level(self, level: u32) -> [u32; 3] {
        self.extent().map(|side| (side >> level).max(1))
    }

    fn levels(self) -> u32 {
        self.extent()
            .into_iter()
            .max()
            .map_or(0, |side| side.max(1).ilog2() + 1)
    }
}

/// A texture a pass reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextureDecl {
    pub name: Cow<'static, str>,
    pub size: TextureSize,
    pub format: TextureFormat,
    /// How many levels, the largest first.
    pub levels: u32,
    #[serde(default)]
    pub wrap: Wrap,
}

impl TextureDecl {
    /// The bytes of its level `level`.
    pub fn level_bytes(&self, level: u32) -> u64 {
        let texels: u64 = self
            .size
            .at_level(level)
            .into_iter()
            .map(u64::from)
            .product();
        texels * u64::from(self.format.texel_bytes())
    }

    /// What it holds on the GPU, and what an instance fills it with.
    pub fn bytes(&self) -> u64 {
        (0..self.levels).map(|level| self.level_bytes(level)).sum()
    }

    pub(crate) fn fault(&self) -> Option<String> {
        let name = &self.name;
        let widest = match self.size {
            TextureSize::D2(_) => WIDEST,
            TextureSize::D3(_) => DEEPEST,
        };
        if !crate::params::is_word(name) {
            return Some(format!("`{name}` is not a texture's name"));
        }
        if self
            .size
            .extent()
            .into_iter()
            .any(|side| side == 0 || side > widest)
        {
            return Some(format!(
                "texture `{name}`: a side is not within 1 to {widest}"
            ));
        }
        if self.levels == 0 || self.levels > self.size.levels() {
            return Some(format!("texture `{name}` has no {} levels", self.levels));
        }
        None
    }
}

/// The bytes an instance fills its declared textures with, once.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Textures(BTreeMap<String, Vec<u8>>);

impl Textures {
    /// `name`'s texels, row by row, its levels one after the other.
    pub fn fill(&mut self, name: &str, texels: Vec<u8>) {
        self.0.insert(name.to_owned(), texels);
    }

    pub fn get(&self, name: &str) -> &[u8] {
        self.0.get(name).map_or(&[], Vec::as_slice)
    }

    /// Every declared texture filled, to the byte, and no other.
    pub(crate) fn check(&self, decls: &[TextureDecl]) -> Result<(), Refusal> {
        if let Some(name) = self.0.keys().find(|n| !decls.iter().any(|d| d.name == **n)) {
            return Err(Refusal(format!("texture `{name}` was not declared")));
        }
        for decl in decls {
            let (given, wanted) = (self.get(&decl.name).len() as u64, decl.bytes());
            if given != wanted {
                return Err(Refusal(format!(
                    "texture `{}` was given {given} bytes, and takes {wanted}",
                    decl.name
                )));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume(side: u32, levels: u32) -> TextureDecl {
        TextureDecl {
            name: "noise".into(),
            size: TextureSize::D3([side; 3]),
            format: TextureFormat::Rgba8Unorm,
            levels,
            wrap: Wrap::Repeat,
        }
    }

    #[test]
    fn a_texture_weighs_every_level() {
        assert_eq!(volume(4, 3).bytes(), 4 * (64 + 8 + 1));
        assert!(volume(4, 3).fault().is_none());
        for bad in [volume(4, 4), volume(4, 0), volume(512, 1), volume(0, 1)] {
            assert!(bad.fault().is_some(), "{bad:?}");
        }
    }

    #[test]
    fn textures_are_filled_to_the_byte() {
        let decls = [volume(4, 1)];
        let mut textures = Textures::default();
        assert!(textures.check(&decls).is_err());
        textures.fill("noise", vec![0; 256]);
        assert_eq!(textures.check(&decls), Ok(()));
        textures.fill("other", Vec::new());
        assert!(textures
            .check(&decls)
            .expect_err("not declared")
            .0
            .contains("other"));
    }
}
