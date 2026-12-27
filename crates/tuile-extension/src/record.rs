// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What a film keeps of the extensions that drew it.

use serde::{Deserialize, Serialize};

use crate::canonical::Digest;
use crate::Version;

/// The extensions a film was made with, beside its scene's digest: two
/// renders of one scene are told apart when an extension changed under them.
///
/// In two halves, so that what is only drawn otherwise is rendered again
/// from the same pack.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FilmRecord {
    /// What was baked for them, in no order of theirs: sorted.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pack: Vec<InPack>,
    /// Each use, in the order they are drawn.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub drawn: Vec<Recorded>,
}

/// What was baked for a use. Not its version nor its parameters: they change
/// a pack only through what the use needs.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InPack {
    pub id: String,
    /// The digest of what it asked for (`Needs::digest`).
    pub needs: String,
    /// The digest of the rows it read; none for a use that reads none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<String>,
}

/// What a use is drawn with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recorded {
    pub id: String,
    pub version: Version,
    /// The digest of its manifest (`Manifest::digest`).
    pub manifest: String,
    /// The digest of its parameters, those left out at their defaults. One
    /// that a scene moves over time is the scene's, and in the scene's
    /// digest.
    pub params: String,
}

impl FilmRecord {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// What its extensions add to the name of a film's pack: nothing where
    /// nothing was baked for them, so that such a pack keeps its name.
    pub fn pack_digest(&self) -> Option<Digest> {
        (!self.pack.is_empty()).then(|| Digest::of(&self.pack))
    }

    /// What they add to the name of the film itself: nothing without one.
    pub fn drawn_digest(&self) -> Option<Digest> {
        (!self.drawn.is_empty()).then(|| Digest::of(&self.drawn))
    }
}
