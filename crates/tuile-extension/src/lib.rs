// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

#![doc = include_str!("../README.md")]

pub mod canonical;
#[cfg(feature = "check")]
pub mod check;
mod frame;
#[cfg(feature = "wgpu")]
pub mod gpu;
mod manifest;
mod needs;
mod offered;
mod params;
mod record;
mod registry;
mod rows;
mod texture;
mod uniform;
pub mod wgsl;

pub use frame::{
    Clock, FrameContext, FrameOut, GeometryOut, GeometrySet, Light, Lit, Readiness, View,
};
pub use manifest::{Extension, Instance, Manifest, PassDecl, Refusal, Setup, Shareable, Version};
pub use needs::{Bounds, Heights, HeightsAsked, Needs, Span};
pub use offered::{Asked, Offered};
pub use params::{Domain, ParamDecl, ParamShape, ParamType, ParamValue, Params, Range};
pub use record::{FilmRecord, InPack, Recorded};
pub use registry::{Held, Registry, Used};
pub use rows::{BakedRows, Cell, Row, Rows};
pub use texture::{TextureDecl, TextureFormat, TextureSize, Textures, Wrap, MOST_TEXTURES};
pub use uniform::{
    FieldKind, RecordWriter, UniformField, UniformLayout, UniformValues, UniformWriter,
    MOST_UNIFORM_BYTES,
};
