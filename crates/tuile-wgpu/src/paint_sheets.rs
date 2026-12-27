// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A host's sheets ([`crate::GroundPaint`]) on the GPU, and how they get
//! there: a band of rows at a time, with the mips those rows complete, in
//! what a frame's uploads leave of its deadline. Four large sheets at once
//! are a frame nobody forgives.

use std::sync::Arc;
use std::time::Duration;

use tuile_core::budget::FrameDeadline;

use crate::ground_paint::GroundPaint;

/// How many levels a sheet's mips are.
pub(crate) fn mips(width: u32, height: u32) -> u32 {
    width.max(height).max(1).ilog2() + 1
}

/// The rows of a sheet made and written at once: the least a frame lays.
const BAND: u32 = 32;

fn to_linear(c: u8) -> f32 {
    let c = f32::from(c) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(c: f32) -> u8 {
    let c = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (c * 255.0 + 0.5) as u8
}

/// sRGB to linear light and back, by table.
struct Codec {
    linear: Vec<f32>,
    coded: Vec<u8>,
}

/// Fine enough that the darkest steps of sRGB are told apart.
const CODED_STEPS: f32 = 8192.0;

type Texel = [f32; 4];

impl Codec {
    fn new() -> Self {
        Self {
            linear: (0..=255).map(to_linear).collect(),
            coded: (0..=CODED_STEPS as u32)
                .map(|i| to_srgb(i as f32 / CODED_STEPS))
                .collect(),
        }
    }

    /// A texel in linear light, premultiplied: filtered straight, a colour's
    /// edge takes the black of the nothing beside it.
    fn read(&self, t: &[u8; 4]) -> Texel {
        let a = f32::from(t[3]) / 255.0;
        let c = |i: usize| self.linear[usize::from(t[i])] * a;
        [c(0), c(1), c(2), a]
    }

    fn write(&self, t: &Texel) -> [u8; 4] {
        let c = |v: f32| self.coded[(v.clamp(0.0, 1.0) * CODED_STEPS + 0.5) as usize];
        [c(t[0]), c(t[1]), c(t[2]), (t[3] * 255.0 + 0.5) as u8]
    }
}

/// One level of a sheet, as far as it is made.
struct Level {
    width: u32,
    height: u32,
    /// How many of its rows are made.
    made: u32,
    /// A row waiting for the next, to make one of the level under.
    waiting: Option<Vec<Texel>>,
    /// Its rows made and not yet written.
    rows: Vec<u8>,
}

/// Rows of a level, ready to be written.
struct Rows {
    level: u32,
    from: u32,
    width: u32,
    count: u32,
    rgba: Vec<u8>,
}

/// A sheet's levels, made row by row from the top: a level's row is made as
/// soon as the two over it are.
struct Pyramid {
    levels: Vec<Level>,
}

impl Pyramid {
    fn new(width: u32, height: u32) -> Self {
        let level = |mip: u32| Level {
            width: (width >> mip).max(1),
            height: (height >> mip).max(1),
            made: 0,
            waiting: None,
            rows: Vec::new(),
        };
        Self {
            levels: (0..mips(width, height)).map(level).collect(),
        }
    }

    fn push(&mut self, codec: &Codec, row: &[u8]) {
        let texels = row.as_chunks::<4>().0.iter().map(|t| codec.read(t));
        self.push_at(codec, 0, texels.collect());
    }

    fn push_at(&mut self, codec: &Codec, at: usize, row: Vec<Texel>) {
        let under = self.levels.get(at + 1).map(|l| (l.width, l.height));
        let Some(level) = self.levels.get_mut(at) else {
            return;
        };
        level.rows.extend(row.iter().flat_map(|t| codec.write(t)));
        let y = level.made;
        level.made += 1;
        let Some((width, height)) = under else {
            return;
        };
        let half = if level.height == 1 {
            halved(&row, &row, width)
        } else if y % 2 == 0 {
            level.waiting = Some(row);
            return;
        } else {
            match level.waiting.take() {
                Some(over) if y / 2 < height => halved(&over, &row, width),
                _ => return,
            }
        };
        self.push_at(codec, at + 1, half);
    }

    /// What was made since it was last asked.
    fn take(&mut self) -> impl Iterator<Item = Rows> + '_ {
        self.levels.iter_mut().enumerate().filter_map(|(i, l)| {
            let rgba = std::mem::take(&mut l.rows);
            let count = rgba.len() as u32 / (4 * l.width);
            (count > 0).then_some(Rows {
                level: i as u32,
                from: l.made - count,
                width: l.width,
                count,
                rgba,
            })
        })
    }
}

/// The row of `width` texels under two rows, each its four neighbours' mean.
fn halved(over: &[Texel], under: &[Texel], width: u32) -> Vec<Texel> {
    let last = over.len().saturating_sub(1);
    (0..width as usize)
        .map(|x| {
            let (a, b) = ((2 * x).min(last), (2 * x + 1).min(last));
            std::array::from_fn(|c| (over[a][c] + over[b][c] + under[a][c] + under[b][c]) / 4.0)
        })
        .collect()
}

/// The sheets on the GPU, with their mips: an array, empty of colour until a
/// host states one.
pub(crate) struct PaintTexture {
    pub view: wgpu::TextureView,
    /// The paint whose sheets it holds, as it was last drawn.
    pub of: Option<GroundPaint>,
    /// The GPU bytes of the sheets held, none for the stand-in's texel.
    pub bytes: u64,
}

impl PaintTexture {
    pub fn empty(device: &wgpu::Device) -> Self {
        Self {
            view: view_of(&texture(device, 1, 1, 1)),
            of: None,
            bytes: 0,
        }
    }

    /// Whether `paint`'s sheets are the ones held.
    pub fn holds(&self, paint: &GroundPaint) -> bool {
        self.of.as_ref().is_some_and(|of| same(of, paint))
    }
}

fn same(a: &GroundPaint, b: &GroundPaint) -> bool {
    Arc::ptr_eq(&a.sheets, &b.sheets)
}

/// Sheets on their way to the GPU: what is drawn meanwhile is not touched.
pub(crate) struct Laying {
    texture: wgpu::Texture,
    paint: GroundPaint,
    codec: Codec,
    pyramid: Pyramid,
    sheet: usize,
    row: u32,
    /// The GPU bytes of the texture it fills.
    pub bytes: u64,
}

impl Laying {
    /// Of `paint`, which [`GroundPaint::check`] has passed.
    pub fn begin(device: &wgpu::Device, paint: &GroundPaint) -> Self {
        let sheets = &paint.sheets;
        let (width, height) = sheets.first().map_or((1, 1), |s| (s.width, s.height));
        let count = sheets.len() as u32;
        let texture = texture(device, width, height, count);
        let held = u64::from(texture.depth_or_array_layers());
        Self {
            texture,
            paint: paint.clone(),
            codec: Codec::new(),
            pyramid: Pyramid::new(width, height),
            sheet: 0,
            row: 0,
            bytes: paint.bytes() / u64::from(count.max(1)) * held,
        }
    }

    pub fn is_of(&self, paint: &GroundPaint) -> bool {
        same(&self.paint, paint)
    }

    /// Lays bands of rows while `deadline` has bytes and time for another —
    /// one at the least, so that a sheet never waits for ever. The bytes
    /// written.
    pub fn lay(&mut self, queue: &wgpu::Queue, deadline: FrameDeadline) -> u64 {
        let began = web_time::Instant::now();
        let within = Duration::from_micros(deadline.time.0);
        let mut moved = 0;
        while !self.is_done() {
            moved += self.lay_a_band(queue);
            if moved >= deadline.bytes.0 || began.elapsed() >= within {
                break;
            }
        }
        moved
    }

    pub fn is_done(&self) -> bool {
        self.sheet >= self.paint.sheets.len()
    }

    /// The texture filled, to be drawn from.
    pub fn done(self) -> PaintTexture {
        PaintTexture {
            view: view_of(&self.texture),
            of: Some(self.paint),
            bytes: self.bytes,
        }
    }

    fn lay_a_band(&mut self, queue: &wgpu::Queue) -> u64 {
        let sheets = self.paint.sheets.clone();
        let Some(sheet) = sheets.get(self.sheet) else {
            return 0;
        };
        let until = (self.row + BAND).min(sheet.height);
        let wide = 4 * sheet.width as usize;
        for y in self.row..until {
            let at = y as usize * wide;
            self.pyramid.push(&self.codec, &sheet.rgba[at..at + wide]);
        }
        self.row = until;
        let mut moved = 0;
        for rows in self.pyramid.take() {
            moved += rows.rgba.len() as u64;
            write(queue, &self.texture, self.sheet as u32, &rows);
        }
        if self.row == sheet.height {
            self.sheet += 1;
            self.row = 0;
            self.pyramid = Pyramid::new(sheet.width, sheet.height);
        }
        moved
    }
}

fn write(queue: &wgpu::Queue, texture: &wgpu::Texture, sheet: u32, rows: &Rows) {
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: rows.level,
            origin: wgpu::Origin3d {
                x: 0,
                y: rows.from,
                z: sheet,
            },
            aspect: wgpu::TextureAspect::All,
        },
        &rows.rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4 * rows.width),
            rows_per_image: Some(rows.count),
        },
        wgpu::Extent3d {
            width: rows.width,
            height: rows.count,
            depth_or_array_layers: 1,
        },
    );
}

fn texture(device: &wgpu::Device, width: u32, height: u32, sheets: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tuile ground paint"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: layers(device, sheets),
        },
        mip_level_count: mips(width, height),
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

fn view_of(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}

/// The layers a texture of `sheets` has: two at the least through OpenGL,
/// where an array of one is no array.
fn layers(device: &wgpu::Device, sheets: u32) -> u32 {
    let least = if crate::context::on_opengl(device) {
        2
    } else {
        1
    };
    sheets.max(least)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground_paint::Sheet;

    /// Every level of `sheet`, its rows given `band` at a time.
    fn levels(sheet: &Sheet, band: usize) -> Vec<Vec<u8>> {
        let codec = Codec::new();
        let mut pyramid = Pyramid::new(sheet.width, sheet.height);
        let mut out = vec![Vec::new(); pyramid.levels.len()];
        for rows in sheet.rgba.chunks(4 * sheet.width as usize * band) {
            for row in rows.chunks(4 * sheet.width as usize) {
                pyramid.push(&codec, row);
            }
            for made in pyramid.take() {
                let level = &mut out[made.level as usize];
                assert_eq!(level.len() as u32, made.from * made.width * 4);
                level.extend(made.rgba);
            }
        }
        out
    }

    /// What the budget is told is every level of every sheet, whatever its
    /// sides, and they come whole however few rows are made at once.
    #[test]
    fn the_bytes_are_every_level_of_every_sheet() {
        for (width, height) in [(4, 4), (7, 3), (1, 6), (5, 1), (64, 40)] {
            let texels = width * height;
            let sheet = Sheet {
                width,
                height,
                rgba: (0..4 * texels).map(|i| (i * 37 % 256) as u8).collect(),
            };
            let paint = GroundPaint {
                bounds: [0.0, 0.0, 0.1, 0.1],
                sheets: Arc::new(vec![sheet.clone(); 2]),
                strength: [1.0; 4],
            };
            let whole = levels(&sheet, height as usize);
            let bytes: usize = whole.iter().map(Vec::len).sum();
            assert_eq!(paint.bytes(), 2 * bytes as u64, "{width} by {height}");
            assert_eq!(whole.last().map(Vec::len), Some(4));
            assert_eq!(levels(&sheet, 1), whole, "{width} by {height}");
        }
    }

    #[test]
    fn a_colours_edge_keeps_its_colour_in_the_mips() {
        let sheet = Sheet {
            width: 2,
            height: 1,
            rgba: vec![255, 0, 0, 255, 0, 255, 0, 0],
        };
        // Half red, half nothing, whatever the colour of nothing: red at half,
        // premultiplied in linear light.
        assert_eq!(levels(&sheet, 1).pop(), Some(vec![188, 0, 0, 128]));
    }
}
