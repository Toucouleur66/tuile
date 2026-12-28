// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

#![doc = include_str!("../README.md")]

pub mod atmosphere;
pub mod brought;
pub mod camera;
pub mod clearance;
pub mod compile;
mod decode;
pub mod define;
pub mod document;
pub mod draw;
pub mod engine;
pub mod error;
pub mod expr;
pub mod extension;
pub mod host;
pub mod look;
pub mod marks;
pub mod path;
pub mod read;
pub mod schema;
pub mod signal;
pub mod sky;
pub mod source;
pub mod surface;
#[cfg(feature = "types")]
pub mod types;
pub mod view;
pub mod write;

pub use atmosphere::{Air, Atmosphere, Preset};
pub use camera::{Camera, CameraSpan, Clear, Follow, Gaze, Heading, Place, Pose, Track};
pub use clearance::{GroundNotGiven, GroundUnknown, GroundWanted};
pub use compile::{compile, ResolvedPace, ResolvedScene, Settle};
pub use define::{Define, Definition, ModuleDefinition, NamedPlace, Ref};
pub use document::{At, Authoring, Document, Moment, Pace, Time, UsePace, When, LANGUAGE_VERSION};
pub use draw::{picture, Marks, Typeset};
pub use error::{ErrorKind, Notation, SceneError};
pub use expr::{Degrees, Ease, Expr, Key};
pub use extension::{Argument, ExtensionDefinition, ExtensionId, ExtensionLayer};
pub use look::Look;
pub use marks::{Text, Trail, Window};
pub use path::Path;
pub use signal::{
    PoseSignal, PoseSignalFactory, SignalFrame, SignalInit, SignalInput, SignalPose, SignalRefused,
    Signals,
};
pub use sky::{Sky, Switch};
pub use source::{
    AssetService, Field, Ground, Layer, LayerKind, Part, Pictures, Provider, Scheme, Stalk, TextOf,
    Tiles, TilesetGround, Visible,
};
pub use view::{Exact, NotGiven, View};
pub use write::Digest;

/// Read a document from its JSON notation.
pub fn from_json(text: &str) -> Result<Document, SceneError> {
    Document::from_value(&read::read_json(text)?)
}

/// Read a document from its YAML notation, through the strict profile
/// ([`read`]).
pub fn from_yaml(text: &str) -> Result<Document, SceneError> {
    Document::from_value(&read::read_yaml(text)?)
}
