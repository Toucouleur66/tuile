// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What a film keeps of the extensions that drew it.

use serde::{Deserialize, Serialize};

use crate::{BakedRows, Manifest, Version};

/// The extensions a film was drawn with, beside its scene's digest: two
/// renders of one scene are told apart when an extension changed under them.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FilmRecord(pub Vec<Recorded>);

/// One of them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recorded {
    pub id: String,
    pub version: Version,
    /// The digest of its manifest ([`Manifest::digest`]).
    pub manifest: String,
    /// The digest of the rows it read; none for an extension that reads none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<String>,
}

impl Recorded {
    pub fn of(manifest: &Manifest, rows: &BakedRows) -> Self {
        Self {
            id: manifest.id.clone().into_owned(),
            version: manifest.version,
            manifest: manifest.digest().to_string(),
            rows: (!rows.is_empty()).then(|| rows.digest().to_string()),
        }
    }
}
