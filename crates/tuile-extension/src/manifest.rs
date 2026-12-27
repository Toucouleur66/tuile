// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What an extension is ([`Manifest`]), and what a host implements
//! ([`Extension`], [`Instance`]).

use std::borrow::Cow;

use serde::{Deserialize, Serialize};

use crate::canonical::Digest;
use crate::{
    FrameContext, FrameOut, Heights, Needs, ParamDecl, Params, Readiness, Span, TextureDecl,
    Textures, UniformField, UniformLayout, MOST_TEXTURES,
};

/// Why something of an extension is not taken, in a sentence.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Refusal(pub String);

/// Shared between threads on native; a page has one.
#[cfg(not(target_arch = "wasm32"))]
pub trait Shareable: Send + Sync {}
#[cfg(not(target_arch = "wasm32"))]
impl<T: Send + Sync + ?Sized> Shareable for T {}
#[cfg(target_arch = "wasm32")]
pub trait Shareable {}
#[cfg(target_arch = "wasm32")]
impl<T: ?Sized> Shareable for T {}

/// What a host registers: a factory, one instance for each use of it.
pub trait Extension: Shareable + 'static {
    /// What it is and contributes: data, read once when it is registered.
    fn manifest(&self) -> &Manifest;

    /// What a use with `params` reads of the scene over the pictures of
    /// `span`: a function of these alone, asked once, before a film is baked.
    fn needs(&self, params: &Params, span: &Span) -> Needs {
        let _ = (params, span);
        Needs::default()
    }

    /// An instance, from its constant parameters, which fills the textures
    /// it declared. Refused with a sentence that names the cause.
    fn instance(&self, setup: &mut Setup<'_>) -> Result<Box<dyn Instance>, Refusal>;
}

/// What an instance is made of.
#[derive(Debug)]
pub struct Setup<'a> {
    pub params: &'a Params,
    /// The relief it asked for ([`Extension::needs`]), in its order. The rows
    /// it asked for are read in every frame (`FrameContext::rows`).
    pub heights: &'a [Heights],
    pub textures: &'a mut Textures,
}

/// One use of an extension.
pub trait Instance: Shareable {
    /// Once a frame, before anything is drawn. What it draws is a function of
    /// `cx` alone: frames are asked for in any order, by any machine.
    fn frame(&mut self, cx: &FrameContext<'_>, out: &mut FrameOut<'_>) -> Readiness;
}

/// A semantic version. A scene names the major; a film records it whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Version(pub u32, pub u32, pub u32);

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// A pass over the picture: one function, called once a pixel of each eye.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PassDecl {
    /// Functions, constants and structs, each named with the prefix
    /// (`crate::check`).
    pub wgsl: Cow<'static, str>,
    /// The function the engine calls:
    /// `fn(coord: vec2u, ray: vec3f[, distance: f32]) -> vec4f`.
    pub function: Cow<'static, str>,
    /// Whether it takes the distance.
    pub distance: bool,
    pub uniform: Cow<'static, [UniformField]>,
    pub textures: Cow<'static, [TextureDecl]>,
}

/// What an extension is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// `owner.name`, lowercase.
    pub id: Cow<'static, str>,
    pub version: Version,
    /// What every name its shader declares starts with, before an
    /// underscore.
    pub prefix: Cow<'static, str>,
    pub params: Cow<'static, [ParamDecl]>,
    /// Whether it contributes shapes.
    pub geometry: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<PassDecl>,
    /// Whether it gives detail up as `FrameContext::quality` says.
    pub scales: bool,
}

impl Manifest {
    /// The digest of its JSON form (RFC 8785, SHA-256), its shader included:
    /// the same from the Rust declaration and from that form read back.
    pub fn digest(&self) -> Digest {
        Digest::of(self)
    }

    /// The bytes its textures and its uniform hold on the GPU, for a picture
    /// of `eyes` eyes.
    pub fn bytes(&self, eyes: u32) -> u64 {
        let Some(pass) = &self.pass else { return 0 };
        let uniform = UniformLayout::of(&pass.uniform).map_or(0, |l| l.bytes());
        let textures: u64 = pass.textures.iter().map(TextureDecl::bytes).sum();
        textures + u64::from(uniform) * u64::from(eyes)
    }

    /// Held to every rule that needs no shader read.
    pub fn check(&self) -> Result<(), Refusal> {
        let refused = |why| Err(self.refusal(Refusal(why)));
        self.fault().map_or(Ok(()), refused)
    }

    /// `why`, naming the extension.
    pub(crate) fn refusal(&self, why: Refusal) -> Refusal {
        Refusal(format!("extension `{}`: {why}", self.id))
    }

    /// Whether it and `other` have one identifier, or one prefix.
    pub(crate) fn shares_a_name(&self, other: &Self) -> bool {
        self.id == other.id || self.prefix == other.prefix
    }

    pub(crate) fn clash(&self, other: &Self) -> Refusal {
        Refusal(format!(
            "extension `{}` takes the names of `{}`",
            self.id, other.id
        ))
    }

    fn fault(&self) -> Option<String> {
        let word = crate::params::is_word;
        let owned = self.id.split_once('.');
        if !owned.is_some_and(|(owner, name)| word(owner) && word(name)) {
            return Some("its identifier is not `owner.name`, lowercase".to_owned());
        }
        if !word(&self.prefix) || self.prefix.starts_with("tuile") {
            return Some(format!("`{}` is not a prefix it may take", self.prefix));
        }
        if !self.geometry && self.pass.is_none() {
            return Some("it contributes nothing".to_owned());
        }
        if let Some(why) = self.params.iter().find_map(ParamDecl::fault) {
            return Some(why);
        }
        self.pass.as_ref().and_then(pass_fault)
    }
}

fn pass_fault(pass: &PassDecl) -> Option<String> {
    if pass.textures.len() > MOST_TEXTURES {
        return Some(format!(
            "{} textures, and a pass reads {MOST_TEXTURES} at the most",
            pass.textures.len()
        ));
    }
    let twice = |t: &TextureDecl| pass.textures.iter().filter(|o| o.name == t.name).count() > 1;
    if let Some(texture) = pass.textures.iter().find(|t| twice(t)) {
        return Some(format!("texture `{}` is declared twice", texture.name));
    }
    pass.textures
        .iter()
        .find_map(TextureDecl::fault)
        .or_else(|| UniformLayout::of(&pass.uniform).err().map(|why| why.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TextureFormat, TextureSize, Wrap};

    const PASS: PassDecl = PassDecl {
        wgsl: Cow::Borrowed("fn slab_over(coord: vec2u, ray: vec3f) -> vec4f { return vec4f(); }"),
        function: Cow::Borrowed("slab_over"),
        distance: false,
        uniform: Cow::Borrowed(&[UniformField::scalar("extinction")]),
        textures: Cow::Borrowed(&[]),
    };
    const SLAB: Manifest = Manifest {
        id: Cow::Borrowed("example.slab"),
        version: Version(1, 2, 3),
        prefix: Cow::Borrowed("slab"),
        params: Cow::Borrowed(&[ParamDecl::number("extinction")
            .at_least(0.0)
            .default(&[0.1])
            .over_time()]),
        geometry: false,
        pass: Some(PASS),
        scales: false,
    };

    /// Declared in Rust or read back from its JSON, a manifest is one, with
    /// one digest; and any change of it, its shader's text included, is
    /// another's.
    #[test]
    fn a_manifests_digest_is_the_same_in_both_notations() {
        let text = serde_json::to_string_pretty(&SLAB).expect("JSON");
        let read: Manifest = serde_json::from_str(&text).expect("reads back");
        assert_eq!(read, SLAB);
        assert_eq!(read.digest(), SLAB.digest());
        let shader = PassDecl {
            wgsl: format!("{} ", PASS.wgsl).into(),
            ..PASS
        };
        let others = [
            Manifest {
                version: Version(1, 2, 4),
                ..SLAB
            },
            Manifest {
                pass: Some(shader),
                ..SLAB
            },
            Manifest {
                scales: true,
                ..SLAB
            },
        ];
        for other in others {
            assert_ne!(other.digest(), SLAB.digest(), "{other:?}");
        }
    }

    #[test]
    fn a_manifest_is_held_to_its_rules_by_name() {
        assert_eq!(SLAB.check(), Ok(()));
        let texture = TextureDecl {
            name: "noise".into(),
            size: TextureSize::D2([4, 4]),
            format: TextureFormat::R8Unorm,
            levels: 1,
            wrap: Wrap::Clamp,
        };
        let with = |textures: Vec<TextureDecl>| Manifest {
            pass: Some(PassDecl {
                textures: textures.into(),
                ..PASS
            }),
            ..SLAB
        };
        let five = (0..5).map(|i| TextureDecl {
            name: format!("noise_{i}").into(),
            ..texture.clone()
        });
        let bad = [
            (
                Manifest {
                    id: "slab".into(),
                    ..SLAB
                },
                "owner.name",
            ),
            (
                Manifest {
                    prefix: "tuile_x".into(),
                    ..SLAB
                },
                "prefix",
            ),
            (Manifest { pass: None, ..SLAB }, "nothing"),
            (with(five.collect()), "5 textures"),
            (with(vec![texture.clone(); 2]), "twice"),
        ];
        for (manifest, said) in bad {
            let why = manifest.check().expect_err(said).0;
            assert!(
                why.contains(said) && why.contains(manifest.id.as_ref()),
                "{why}"
            );
        }
        // Its uniform's sixteen bytes an eye, and the texture's sixteen.
        assert_eq!(with(vec![texture]).bytes(2), 16 + 2 * 16);
    }
}
