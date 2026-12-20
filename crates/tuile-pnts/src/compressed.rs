// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Compressed geometry, as the standard's extensions carry it: the
//! point-cloud tile's `3DTILES_draco_point_compression` and glTF's
//! `KHR_draco_mesh_compression`. One stream holds some or all of a tile's
//! attributes, each named by an id the extension's JSON gives; a mesh's
//! stream also holds its triangles.
//!
//! [`decode`] reads a stream into typed columns, bounded by what the tile
//! itself states ([`Limits`]): a stream that claims more points, faces or
//! bytes than its tile is refused before anything is allocated for them. A
//! quantized attribute is handed over as its integers and its grid
//! ([`Quantized`]), so a position is placed in f64 and never passes through
//! the decoder's f32.

use draco_core::attribute_transform::AttributeTransformType;
use draco_core::{
    DataType, DecodeLimits, DecoderBuffer, DracoError, ErrorKind, FaceIndex, GeometryAttributeType,
    Mesh, MeshDecoder, PointAttribute,
};

use crate::Values;

/// What a stream may hold at most, from its tile's own counts: the points
/// (`POINTS_LENGTH`, an accessor's `count`), the triangles (an index
/// accessor's `count` / 3), and the bytes of every attribute the tile names,
/// at the widest a component can be decoded to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub points: u64,
    pub faces: u64,
    pub bytes: u64,
}

impl Limits {
    /// The widest a decoded component is: a 64-bit scalar.
    pub const WIDEST_COMPONENT: u64 = 8;

    /// The limits of a tile of `points` points and `faces` triangles whose
    /// named attributes have `components` components in all.
    pub fn of(points: u64, faces: u64, components: u64) -> Self {
        Self {
            points,
            faces,
            bytes: points
                .saturating_mul(components)
                .saturating_mul(Self::WIDEST_COMPONENT),
        }
    }

    fn decoder(&self) -> DecodeLimits {
        DecodeLimits::default()
            .with_max_points(self.points)
            .with_max_faces(self.faces)
            .with_max_decoded_bytes(self.bytes)
    }
}

/// Why a stream was not decoded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CompressedError {
    /// The stream ends before what it declares: a tile cut short.
    #[error("compressed geometry ends early: {0}")]
    Truncated(String),
    /// The stream claims more than its tile states (points, triangles or
    /// bytes): refused before allocating for it.
    #[error("compressed geometry claims more than its tile states: {0}")]
    BeyondTheTile(String),
    /// The stream claims more than its own bytes could describe.
    #[error("compressed geometry claims more than its bytes hold: {0}")]
    BeyondItsBytes(String),
    /// A bitstream version or a coding the decoder does not know.
    #[error("compressed geometry uses what is not decoded: {0}")]
    Unsupported(String),
    /// The stream is whole and wrong.
    #[error("corrupt compressed geometry: {0}")]
    Corrupt(String),
    /// The extension names an attribute id the stream does not hold.
    #[error("compressed geometry holds no attribute {0}")]
    MissingAttribute(u32),
}

impl From<DracoError> for CompressedError {
    fn from(e: DracoError) -> Self {
        let message = e.to_string();
        match e.kind() {
            ErrorKind::Buffer => Self::Truncated(message),
            ErrorKind::LimitExceeded => Self::BeyondTheTile(message),
            ErrorKind::AllocationExceedsInput => Self::BeyondItsBytes(message),
            ErrorKind::UnsupportedVersion
            | ErrorKind::UnknownVersion
            | ErrorKind::UnsupportedFeature
            | ErrorKind::BitstreamVersionUnsupported => Self::Unsupported(message),
            _ => Self::Corrupt(message),
        }
    }
}

/// A decoded stream: its points, its triangles (none for a point cloud), and
/// its attributes by id.
#[derive(Debug, Clone, PartialEq)]
pub struct Decoded {
    pub points: usize,
    pub faces: Vec<[u32; 3]>,
    pub attributes: Vec<Attribute>,
}

impl Decoded {
    /// The attribute the extension calls `id`.
    pub fn attribute(&self, id: u32) -> Result<&Attribute, CompressedError> {
        self.attributes
            .iter()
            .find(|a| a.id == id)
            .ok_or(CompressedError::MissingAttribute(id))
    }
}

/// One attribute: `components` values a point.
#[derive(Debug, Clone, PartialEq)]
pub struct Attribute {
    /// The id the extension's JSON names it by.
    pub id: u32,
    pub components: u8,
    /// Whether integer values stand for [0, 1] (or [-1, 1]).
    pub normalized: bool,
    pub values: Stored,
}

impl Attribute {
    /// Point `row`'s component `component`, in f64.
    pub fn get(&self, row: usize, component: usize) -> Option<f64> {
        if component >= usize::from(self.components) {
            return None;
        }
        let at = row.checked_mul(usize::from(self.components))? + component;
        match &self.values {
            Stored::Plain(values) => values.get(at),
            Stored::Quantized(q) => q.get(at, component),
        }
    }
}

/// How an attribute's values are held.
#[derive(Debug, Clone, PartialEq)]
pub enum Stored {
    /// As the stream typed them.
    Plain(Values),
    /// Integers on a grid: see [`Quantized`].
    Quantized(Quantized),
}

/// Values quantized on a grid of `2^bits` steps over `range` from `min`:
/// value = `min[c] + q × range / (2^bits − 1)`, in f64. The decoded value
/// lies within half a step ([`Self::step`]) of the one encoded.
#[derive(Debug, Clone, PartialEq)]
pub struct Quantized {
    pub values: Vec<i32>,
    pub min: Vec<f64>,
    pub range: f64,
    pub bits: u8,
}

impl Quantized {
    /// One step of the grid.
    pub fn step(&self) -> f64 {
        let steps = (1u64 << self.bits).saturating_sub(1).max(1);
        self.range / steps as f64
    }

    /// Value `at` (component `component` of its point), in f64.
    pub fn get(&self, at: usize, component: usize) -> Option<f64> {
        let q = *self.values.get(at)?;
        Some(self.min.get(component)? + f64::from(q) * self.step())
    }
}

/// Decodes `bytes`, a stream of a point cloud or of a triangle mesh, within
/// `limits`.
pub fn decode(bytes: &[u8], limits: Limits) -> Result<Decoded, CompressedError> {
    let mut mesh = Mesh::new();
    let mut decoder = MeshDecoder::new();
    // Every attribute a quantization grid can hold is handed over on it; the
    // normals' octahedral coding is undone by the decoder, unit vectors
    // having no metres to lose.
    for kind in [
        GeometryAttributeType::Position,
        GeometryAttributeType::Color,
        GeometryAttributeType::TexCoord,
        GeometryAttributeType::Generic,
    ] {
        decoder.set_skip_attribute_transform(kind);
    }
    let mut buffer = DecoderBuffer::new(bytes).with_limits(limits.decoder());
    decoder.decode(&mut buffer, &mut mesh)?;
    let points = mesh.num_points();
    let faces = faces(&mesh, points)?;
    let attributes = (0..mesh.num_attributes())
        .map(|i| attribute(mesh.try_attribute_mut(i)?, points))
        .collect::<Result<_, _>>()?;
    Ok(Decoded {
        points,
        faces,
        attributes,
    })
}

/// The triangles, each corner a point the stream holds.
fn faces(mesh: &Mesh, points: usize) -> Result<Vec<[u32; 3]>, CompressedError> {
    let mut out = Vec::new();
    out.try_reserve_exact(mesh.num_faces())
        .map_err(|_| CompressedError::BeyondItsBytes("triangles".to_owned()))?;
    for f in 0..mesh.num_faces() {
        let index = u32::try_from(f)
            .map_err(|_| CompressedError::BeyondTheTile("triangle count".to_owned()))?;
        let corners = mesh.face(FaceIndex(index)).map(|p| p.0);
        if corners.iter().any(|c| *c as usize >= points) {
            return Err(CompressedError::Corrupt(format!(
                "triangle {f} names a point past the {points} held"
            )));
        }
        out.push(corners);
    }
    Ok(out)
}

/// One attribute, taken out of the decoder's storage.
fn attribute(a: &mut PointAttribute, points: usize) -> Result<Attribute, CompressedError> {
    let id = a.unique_id();
    let components = a.num_components();
    let normalized = a.normalized();
    let grid = quantization(a);
    let data_type = a.data_type();
    let bytes = a.take_packed_bytes(points)?;
    let values = match grid {
        // Portable values are 32-bit integers, signed or not as the stream's
        // version has them: below 2^31 either way, the grid having 31 bits
        // at most.
        Some((bits, min, range)) if matches!(data_type, DataType::Int32 | DataType::Uint32) => {
            Stored::Quantized(Quantized {
                values: bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|b| i32::from_le_bytes(*b))
                    .collect(),
                min,
                range,
                bits,
            })
        }
        _ => Stored::Plain(typed(data_type, &bytes)?),
    };
    Ok(Attribute {
        id,
        components,
        normalized,
        values,
    })
}

/// The grid of a quantized attribute: its bits, its minimum per component
/// and its range, as the stream stores them (`i32`, then `f32` each).
fn quantization(a: &PointAttribute) -> Option<(u8, Vec<f64>, f64)> {
    let data = a.attribute_transform_data()?;
    if data.transform_type() != AttributeTransformType::QuantizationTransform {
        return None;
    }
    let bits = u8::try_from(data.get_parameter_value::<i32>(0)?).ok()?;
    let components = usize::from(a.num_components());
    let min = (0..components)
        .map(|c| data.get_parameter_value::<f32>(4 + 4 * c).map(f64::from))
        .collect::<Option<Vec<_>>>()?;
    let range = f64::from(data.get_parameter_value::<f32>(4 + 4 * components)?);
    (1..=31).contains(&bits).then_some((bits, min, range))
}

/// Packed little-endian values of `data_type`, typed.
fn typed(data_type: DataType, bytes: &[u8]) -> Result<Values, CompressedError> {
    let values = match data_type {
        DataType::Int8 => Values::I8(bytes.iter().map(|b| *b as i8).collect()),
        DataType::Uint8 => Values::U8(bytes.to_vec()),
        DataType::Int16 => Values::I16(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| i16::from_le_bytes(*b))
                .collect(),
        ),
        DataType::Uint16 => Values::U16(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes(*b))
                .collect(),
        ),
        DataType::Int32 => Values::I32(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| i32::from_le_bytes(*b))
                .collect(),
        ),
        DataType::Uint32 => Values::U32(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| u32::from_le_bytes(*b))
                .collect(),
        ),
        DataType::Float32 => Values::F32(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect(),
        ),
        DataType::Float64 => Values::F64(
            bytes
                .as_chunks::<8>()
                .0
                .iter()
                .map(|b| f64::from_le_bytes(*b))
                .collect(),
        ),
        other => {
            return Err(CompressedError::Unsupported(format!(
                "attribute values of type {other:?}"
            )))
        }
    };
    Ok(values)
}
