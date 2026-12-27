// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A pass's uniform: declared field by field, laid out here for every
//! backend, and packed for the eye that draws. A place on the Earth is f64
//! until then.

use std::borrow::Cow;

use glam::DVec3;
use serde::{Deserialize, Serialize};

use crate::Refusal;

/// The most a uniform weighs: within what WebGL2 guarantees a block, with
/// room for the engine's own.
pub const MOST_UNIFORM_BYTES: u32 = 4096;

/// What a field holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    /// A place on the Earth, handed to the shader from the eye that draws:
    /// `vec3f`.
    Position,
    /// A unit vector along the Earth's axes: `vec3f`.
    Direction,
    /// `f32`.
    Scalar,
    /// `vec4f`.
    Vec4,
    /// Linear, scene units: `vec4f`.
    Colour,
    /// `u32`.
    Count,
    /// Up to `at_most` records of `fields`, zero past those written: an
    /// array.
    Records {
        fields: Cow<'static, [UniformField]>,
        at_most: u32,
    },
}

/// One field of a pass's uniform, under the name the shader reads it by.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UniformField {
    pub name: Cow<'static, str>,
    pub kind: FieldKind,
}

impl UniformField {
    const fn of(name: &'static str, kind: FieldKind) -> Self {
        Self {
            name: Cow::Borrowed(name),
            kind,
        }
    }
    pub const fn position(name: &'static str) -> Self {
        Self::of(name, FieldKind::Position)
    }
    pub const fn direction(name: &'static str) -> Self {
        Self::of(name, FieldKind::Direction)
    }
    pub const fn scalar(name: &'static str) -> Self {
        Self::of(name, FieldKind::Scalar)
    }
    pub const fn vec4(name: &'static str) -> Self {
        Self::of(name, FieldKind::Vec4)
    }
    pub const fn colour(name: &'static str) -> Self {
        Self::of(name, FieldKind::Colour)
    }
    pub const fn count(name: &'static str) -> Self {
        Self::of(name, FieldKind::Count)
    }
    pub const fn records(
        name: &'static str,
        fields: &'static [UniformField],
        at_most: u32,
    ) -> Self {
        Self::of(
            name,
            FieldKind::Records {
                fields: Cow::Borrowed(fields),
                at_most,
            },
        )
    }
}

/// A field where the shader reads it.
#[derive(Debug, Clone, PartialEq)]
struct Placed {
    name: String,
    kind: Plain,
    offset: u32,
}

/// A kind that is no list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plain {
    Position,
    Direction,
    Scalar,
    Vec4,
    Colour,
    Count,
}

impl Plain {
    fn of(kind: &FieldKind) -> Option<Self> {
        Some(match kind {
            FieldKind::Position => Self::Position,
            FieldKind::Direction => Self::Direction,
            FieldKind::Scalar => Self::Scalar,
            FieldKind::Vec4 => Self::Vec4,
            FieldKind::Colour => Self::Colour,
            FieldKind::Count => Self::Count,
            FieldKind::Records { .. } => return None,
        })
    }

    /// Its WGSL type, its size and its alignment.
    fn wgsl(self) -> (&'static str, u32, u32) {
        match self {
            Self::Position | Self::Direction => ("vec3f", 12, 16),
            Self::Scalar => ("f32", 4, 4),
            Self::Vec4 | Self::Colour => ("vec4f", 16, 16),
            Self::Count => ("u32", 4, 4),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct List {
    name: String,
    fields: Vec<Placed>,
    offset: u32,
    stride: u32,
    at_most: u32,
}

/// Where each field of a uniform stands, by the rules of WGSL's uniform
/// address space, which WebGL2's blocks keep too.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UniformLayout {
    fields: Vec<Placed>,
    lists: Vec<List>,
    bytes: u32,
}

impl UniformLayout {
    /// The plain fields first, in their order, then the lists: sixteen bytes
    /// hold a direction and a scalar side by side.
    pub fn of(fields: &[UniformField]) -> Result<Self, Refusal> {
        let (placed, end) = place(fields.iter().filter(|f| Plain::of(&f.kind).is_some()))?;
        let mut layout = Self {
            fields: placed,
            lists: Vec::new(),
            bytes: end.next_multiple_of(16),
        };
        for field in fields {
            let FieldKind::Records { fields, at_most } = &field.kind else {
                continue;
            };
            let name = word(&field.name)?;
            if *at_most == 0 || fields.is_empty() {
                return Err(Refusal(format!("uniform field `{name}` holds nothing")));
            }
            let (fields, end) = place(fields.iter())?;
            let stride = end.next_multiple_of(16);
            let offset = layout.bytes;
            layout.bytes = stride
                .checked_mul(*at_most)
                .and_then(|list| offset.checked_add(list))
                .unwrap_or(u32::MAX);
            layout.lists.push(List {
                name,
                fields,
                offset,
                stride,
                at_most: *at_most,
            });
        }
        if layout.bytes > MOST_UNIFORM_BYTES {
            return Err(Refusal(format!(
                "the uniform is {} bytes, over the {MOST_UNIFORM_BYTES} every backend takes",
                layout.bytes
            )));
        }
        let mut names: Vec<&str> = layout.fields.iter().map(|f| f.name.as_str()).collect();
        names.extend(layout.lists.iter().map(|l| l.name.as_str()));
        distinct(names)?;
        Ok(layout)
    }

    /// What it weighs, a whole number of sixteens; zero for no field.
    pub fn bytes(&self) -> u32 {
        self.bytes
    }

    /// Its WGSL declaration, as `{prefix}_Uniform`.
    pub(crate) fn wgsl(&self, prefix: &str) -> String {
        let mut records = String::new();
        let mut members = members(&self.fields);
        for list in &self.lists {
            let name = format!("{prefix}_{}_Record", list.name);
            records += &format!("struct {name} {{\n{}}}\n", self::members(&list.fields));
            members += &format!(
                "    @align(16) {}: array<{name}, {}>,\n",
                list.name, list.at_most
            );
        }
        format!("{records}struct {prefix}_Uniform {{\n{members}}}\n")
    }
}

/// The members of a struct whose first is aligned to sixteen, and so is it.
fn members(fields: &[Placed]) -> String {
    let member = |(i, field): (usize, &Placed)| {
        let align = if i == 0 { "@align(16) " } else { "" };
        format!("    {align}{}: {},\n", field.name, field.kind.wgsl().0)
    };
    fields.iter().enumerate().map(member).collect()
}

fn place<'f>(
    fields: impl Iterator<Item = &'f UniformField>,
) -> Result<(Vec<Placed>, u32), Refusal> {
    let mut at = 0u32;
    let mut placed = Vec::new();
    for field in fields {
        let name = word(&field.name)?;
        let Some(kind) = Plain::of(&field.kind) else {
            return Err(Refusal(format!(
                "uniform field `{name}` is a list within a list"
            )));
        };
        let (_, size, align) = kind.wgsl();
        let offset = at.next_multiple_of(align);
        at = offset + size;
        placed.push(Placed { name, kind, offset });
    }
    distinct(placed.iter().map(|f| f.name.as_str()).collect())?;
    Ok((placed, at))
}

fn word(name: &str) -> Result<String, Refusal> {
    if crate::params::is_word(name) {
        Ok(name.to_owned())
    } else {
        Err(Refusal(format!("`{name}` is not a uniform field's name")))
    }
}

fn distinct(mut names: Vec<&str>) -> Result<(), Refusal> {
    names.sort_unstable();
    match names.windows(2).find(|pair| pair[0] == pair[1]) {
        Some(pair) => Err(Refusal(format!(
            "uniform field `{}` is declared twice",
            pair[0]
        ))),
        None => Ok(()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Value {
    Place(DVec3),
    Floats([f32; 4], u32),
    Count(u32),
}

/// A frame's values, whole in f64 where they are places.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UniformValues {
    values: Vec<(u32, Value)>,
    bytes: u32,
}

impl UniformValues {
    /// The bytes the shader reads, for an eye at `eye`, Earth-centred
    /// metres: each place from that eye, and only then narrowed.
    pub fn packed(&self, eye: DVec3) -> Vec<u8> {
        let mut out = vec![0u8; self.bytes as usize];
        let mut put = |at: u32, bytes: &[u8]| {
            let at = at as usize;
            if let Some(room) = out.get_mut(at..at + bytes.len()) {
                room.copy_from_slice(bytes);
            }
        };
        for (at, value) in &self.values {
            match value {
                Value::Place(place) => {
                    put(
                        *at,
                        bytemuck::bytes_of(&(*place - eye).as_vec3().to_array()),
                    );
                }
                Value::Floats(xs, count) => {
                    put(*at, bytemuck::cast_slice(&xs[..*count as usize]));
                }
                Value::Count(n) => put(*at, bytemuck::bytes_of(n)),
            }
        }
        out
    }
}

/// Writes a frame's uniform by the names declared. Each field is written
/// every frame: what one frame draws never depends on another.
#[derive(Debug)]
pub struct UniformWriter<'l> {
    layout: &'l UniformLayout,
    values: UniformValues,
    fault: Option<String>,
}

impl<'l> UniformWriter<'l> {
    pub fn new(layout: &'l UniformLayout) -> Self {
        Self {
            layout,
            values: UniformValues {
                values: Vec::new(),
                bytes: layout.bytes,
            },
            fault: None,
        }
    }

    pub fn position(&mut self, name: &str, place: DVec3) {
        self.write(name, Written::Position(place));
    }
    pub fn direction(&mut self, name: &str, unit: DVec3) {
        self.write(name, Written::Direction(unit));
    }
    pub fn scalar(&mut self, name: &str, x: f64) {
        self.write(name, Written::Scalar(x));
    }
    pub fn vec4(&mut self, name: &str, v: [f64; 4]) {
        self.write(name, Written::Vec4(v));
    }
    pub fn colour(&mut self, name: &str, c: [f64; 4]) {
        self.write(name, Written::Colour(c));
    }
    pub fn count(&mut self, name: &str, n: u32) {
        self.write(name, Written::Count(n));
    }

    /// The `i`th record of the list `name`.
    pub fn record(&mut self, name: &str, i: usize, write: impl FnOnce(&mut RecordWriter<'_, 'l>)) {
        let layout = self.layout;
        let list = layout.lists.iter().find(|l| l.name == name);
        match list.filter(|l| i < l.at_most as usize) {
            Some(list) => write(&mut RecordWriter {
                base: list.offset + list.stride * i as u32,
                fields: &list.fields,
                uniform: self,
            }),
            None => self.refuse(format!("the uniform has no record {i} of `{name}`")),
        }
    }

    fn write(&mut self, name: &str, value: Written) {
        let layout = self.layout;
        self.write_in(0, &layout.fields, name, value);
    }

    fn write_in(&mut self, base: u32, fields: &[Placed], name: &str, value: Written) {
        match fields.iter().find(|f| f.name == name) {
            Some(field) if field.kind == value.kind() => {
                if value.is_finite() {
                    let at = base + field.offset;
                    self.values.values.retain(|(there, _)| *there != at);
                    self.values.values.push((at, value.narrowed()));
                } else {
                    self.refuse(format!("uniform field `{name}` is not finite"));
                }
            }
            Some(field) => self.refuse(format!(
                "uniform field `{name}` is a {:?}, not a {:?}",
                field.kind,
                value.kind()
            )),
            None => self.refuse(format!("the uniform has no field `{name}`")),
        }
    }

    fn refuse(&mut self, why: String) {
        self.fault.get_or_insert(why);
    }

    /// The values, whole, or the first thing wrong with them.
    pub fn finish(self) -> Result<UniformValues, Refusal> {
        if let Some(why) = self.fault {
            return Err(Refusal(why));
        }
        let written = |f: &&Placed| self.values.values.iter().any(|(at, _)| *at == f.offset);
        match self.layout.fields.iter().find(|f| !written(f)) {
            Some(field) => Err(Refusal(format!(
                "uniform field `{}` was not written this frame",
                field.name
            ))),
            None => Ok(self.values),
        }
    }
}

/// Writes one record of a list.
#[derive(Debug)]
pub struct RecordWriter<'w, 'l> {
    base: u32,
    fields: &'l [Placed],
    uniform: &'w mut UniformWriter<'l>,
}

impl RecordWriter<'_, '_> {
    pub fn position(&mut self, name: &str, place: DVec3) {
        self.write(name, Written::Position(place));
    }
    pub fn direction(&mut self, name: &str, unit: DVec3) {
        self.write(name, Written::Direction(unit));
    }
    pub fn scalar(&mut self, name: &str, x: f64) {
        self.write(name, Written::Scalar(x));
    }
    pub fn vec4(&mut self, name: &str, v: [f64; 4]) {
        self.write(name, Written::Vec4(v));
    }
    pub fn colour(&mut self, name: &str, c: [f64; 4]) {
        self.write(name, Written::Colour(c));
    }
    pub fn count(&mut self, name: &str, n: u32) {
        self.write(name, Written::Count(n));
    }

    fn write(&mut self, name: &str, value: Written) {
        self.uniform.write_in(self.base, self.fields, name, value);
    }
}

/// A value as an instance writes it.
#[derive(Debug, Clone, Copy)]
enum Written {
    Position(DVec3),
    Direction(DVec3),
    Scalar(f64),
    Vec4([f64; 4]),
    Colour([f64; 4]),
    Count(u32),
}

impl Written {
    fn kind(&self) -> Plain {
        match self {
            Self::Position(_) => Plain::Position,
            Self::Direction(_) => Plain::Direction,
            Self::Scalar(_) => Plain::Scalar,
            Self::Vec4(_) => Plain::Vec4,
            Self::Colour(_) => Plain::Colour,
            Self::Count(_) => Plain::Count,
        }
    }

    fn is_finite(&self) -> bool {
        match self {
            Self::Position(v) | Self::Direction(v) => v.is_finite(),
            Self::Scalar(x) => (*x as f32).is_finite(),
            Self::Vec4(v) | Self::Colour(v) => v.iter().all(|x| (*x as f32).is_finite()),
            Self::Count(_) => true,
        }
    }

    fn narrowed(self) -> Value {
        match self {
            Self::Position(place) => Value::Place(place),
            Self::Direction(d) => Value::Floats([d.x as f32, d.y as f32, d.z as f32, 0.0], 3),
            Self::Scalar(x) => Value::Floats([x as f32, 0.0, 0.0, 0.0], 1),
            Self::Vec4(v) | Self::Colour(v) => Value::Floats(v.map(|x| x as f32), 4),
            Self::Count(n) => Value::Count(n),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECORD: &[UniformField] = &[UniformField::scalar("base"), UniformField::scalar("top")];
    const FIELDS: &[UniformField] = &[
        UniformField::position("anchor"),
        UniformField::records("slabs", RECORD, 3),
        UniformField::scalar("extinction"),
        UniformField::colour("colour"),
        UniformField::count("many"),
    ];

    fn float(bytes: &[u8], at: usize) -> f32 {
        f32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
    }

    /// A place on the Earth is metres from the eye by the time it is f32,
    /// whichever eye draws: its millimetres are there.
    #[test]
    fn a_place_is_narrowed_from_the_eye_that_draws() {
        let layout = UniformLayout::of(FIELDS).expect("sound");
        let mut writer = UniformWriter::new(&layout);
        let anchor = DVec3::new(4_400_123.456_7, 600_234.567_8, 4_500_345.678_9);
        writer.position("anchor", anchor);
        writer.scalar("extinction", 0.5);
        writer.colour("colour", [1.0, 2.0, 3.0, 1.0]);
        writer.count("many", 1);
        writer.record("slabs", 1, |slab| {
            slab.scalar("base", 100.0);
            slab.scalar("top", 200.0);
        });
        let values = writer.finish().expect("whole");
        for eye in [anchor + DVec3::splat(40.25), anchor - DVec3::X * 0.065] {
            let bytes = values.packed(eye);
            assert_eq!(bytes.len(), layout.bytes() as usize);
            let from_eye = anchor - eye;
            for (i, exact) in from_eye.to_array().into_iter().enumerate() {
                let off = f64::from(float(&bytes, 4 * i)) - exact;
                assert!(off.abs() < 1e-5, "{off}");
            }
            // The scalar beside the place, the colour, the count; then the
            // lists, each record sixteen bytes.
            assert_eq!(float(&bytes, 12), 0.5);
            assert_eq!(float(&bytes, 20), 2.0);
            assert_eq!(bytes[32], 1);
            assert_eq!((float(&bytes, 48), float(&bytes, 64)), (0.0, 100.0));
            assert_eq!(float(&bytes, 68), 200.0);
        }
        assert_eq!(layout.bytes(), 48 + 3 * 16);
    }

    #[test]
    fn what_is_not_written_or_not_declared_is_refused() {
        let layout = UniformLayout::of(&FIELDS[2..3]).expect("sound");
        let of = |write: &dyn Fn(&mut UniformWriter<'_>)| {
            let mut writer = UniformWriter::new(&layout);
            write(&mut writer);
            writer.finish().err().map(|why| why.0).unwrap_or_default()
        };
        assert_eq!(of(&|w| w.scalar("extinction", 1.0)), "");
        assert!(of(&|_| ()).contains("not written"));
        assert!(of(&|w| w.scalar("extinct", 1.0)).contains("no field"));
        assert!(of(&|w| w.count("extinction", 1)).contains("is a Scalar"));
        assert!(of(&|w| w.scalar("extinction", f64::NAN)).contains("finite"));
        assert!(of(&|w| w.record("slabs", 0, |_| ())).contains("no record"));
    }

    #[test]
    fn a_uniform_past_what_every_backend_takes_is_refused() {
        const WIDE: &[UniformField] = &[UniformField::vec4("v")];
        let of = |fields: Vec<UniformField>| UniformLayout::of(&fields).err().map(|w| w.0);
        assert_eq!(of(vec![UniformField::records("rows", WIDE, 256)]), None);
        let over = of(vec![UniformField::records("rows", WIDE, 257)]);
        assert!(over.is_some_and(|why| why.contains("4112")));
        let twice = of(vec![UniformField::scalar("a"), UniformField::vec4("a")]);
        assert!(twice.is_some_and(|why| why.contains("twice")));
    }
}
