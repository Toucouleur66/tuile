// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! AV1 in an mp4, written box by box.
//!
//! The container crate this muxer uses for H.264 has no AV1 sample entry, and
//! what a film needs is small: one video track, a constant frame rate, no
//! reordering. So the boxes are written here — ISO/IEC 14496-12 for the file,
//! the AV1 ISOBMFF binding for the `av01` entry and its `av1C` record.
//!
//! Layout: `ftyp`, one `mdat` holding every sample back to back, then `moov`.
//! The samples are a single chunk, so one offset places them all.

use crate::Mp4Error;

/// The temporal delimiter OBU an encoder puts at the head of each temporal
/// unit: type 2, with a size field of zero. The binding says a sample should
/// not carry it.
const TEMPORAL_DELIMITER: [u8; 2] = [0x12, 0x00];

pub(crate) struct Av1Writer {
    width: u16,
    height: u16,
    timescale: u32,
    ticks: u32,
    config: Vec<u8>,
    data: Vec<u8>,
    sizes: Vec<u32>,
    sync: Vec<u32>,
}

/// A box: its size, its four letters, its body.
fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend(((body.len() + 8) as u32).to_be_bytes());
    out.extend(kind);
    out.extend(body);
    out
}

/// A full box: version and flags ahead of the body.
fn full(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut inner = Vec::with_capacity(body.len() + 4);
    inner.push(version);
    inner.extend(&flags.to_be_bytes()[1..]);
    inner.extend(body);
    boxed(kind, &inner)
}

fn be32(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// The identity transform every header carries.
const MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

impl Av1Writer {
    /// `config` is the `av1C` record: the four bytes an encoder derives from
    /// its sequence header, optionally followed by config OBUs.
    pub(crate) fn new(
        width: u16,
        height: u16,
        fps: u32,
        ticks: u32,
        config: &[u8],
    ) -> Result<Self, Mp4Error> {
        // marker 1, version 1.
        if config.len() < 4 || config[0] != 0x81 {
            return Err(Mp4Error::BadAv1c("not an av1C record"));
        }
        Ok(Self {
            width,
            height,
            timescale: fps * ticks,
            ticks,
            config: config.to_vec(),
            data: Vec::new(),
            sizes: Vec::new(),
            sync: Vec::new(),
        })
    }

    pub(crate) fn config(&self) -> &[u8] {
        &self.config
    }

    pub(crate) fn push(&mut self, unit: &[u8], key: bool) {
        let sample = unit.strip_prefix(&TEMPORAL_DELIMITER).unwrap_or(unit);
        self.data.extend_from_slice(sample);
        self.sizes.push(sample.len() as u32);
        if key {
            self.sync.push(self.sizes.len() as u32);
        }
    }

    pub(crate) fn finish(self) -> Vec<u8> {
        let frames = self.sizes.len() as u32;
        let media_duration = frames * self.ticks;
        // The movie header counts in milliseconds.
        let movie_duration =
            (u64::from(media_duration) * 1000 / u64::from(self.timescale.max(1))) as u32;

        let ftyp = boxed(
            b"ftyp",
            &[
                b"isom".as_slice(),
                &512u32.to_be_bytes(),
                b"isomiso2av01mp41",
            ]
            .concat(),
        );
        // A 64-bit size: a long film at full size passes four gigabytes.
        let mdat_header = [
            &1u32.to_be_bytes()[..],
            b"mdat",
            &(self.data.len() as u64 + 16).to_be_bytes(),
        ]
        .concat();
        let first_sample = (ftyp.len() + mdat_header.len()) as u64;

        let mut entry = Vec::new();
        entry.extend([0u8; 6]); // reserved
        entry.extend(1u16.to_be_bytes()); // data reference index
        entry.extend([0u8; 16]); // pre-defined, reserved
        entry.extend(self.width.to_be_bytes());
        entry.extend(self.height.to_be_bytes());
        entry.extend(be32(&[0x0048_0000, 0x0048_0000, 0])); // 72 dpi, reserved
        entry.extend(1u16.to_be_bytes()); // frames per sample
        entry.extend([0u8; 32]); // compressor name
        entry.extend(0x0018u16.to_be_bytes()); // depth
        entry.extend(0xffffu16.to_be_bytes()); // pre-defined
        entry.extend(boxed(b"av1C", &self.config));

        let stbl = [
            full(
                b"stsd",
                0,
                0,
                &[&1u32.to_be_bytes()[..], &boxed(b"av01", &entry)].concat(),
            ),
            full(b"stts", 0, 0, &be32(&[1, frames, self.ticks])),
            full(b"stsc", 0, 0, &be32(&[1, 1, frames, 1])),
            full(
                b"stsz",
                0,
                0,
                &[be32(&[0, frames]), be32(&self.sizes)].concat(),
            ),
            full(
                b"co64",
                0,
                0,
                &[&1u32.to_be_bytes()[..], &first_sample.to_be_bytes()].concat(),
            ),
            full(
                b"stss",
                0,
                0,
                &[be32(&[self.sync.len() as u32]), be32(&self.sync)].concat(),
            ),
        ]
        .concat();
        let minf = [
            full(b"vmhd", 0, 1, &[0u8; 8]),
            boxed(
                b"dinf",
                &full(
                    b"dref",
                    0,
                    0,
                    &[&1u32.to_be_bytes()[..], &full(b"url ", 0, 1, &[])].concat(),
                ),
            ),
            boxed(b"stbl", &stbl),
        ]
        .concat();
        let mdia = [
            // Language 'und', packed five bits a letter.
            full(
                b"mdhd",
                0,
                0,
                &[
                    be32(&[0, 0, self.timescale, media_duration]),
                    vec![0x55, 0xc4, 0, 0],
                ]
                .concat(),
            ),
            full(
                b"hdlr",
                0,
                0,
                &[&[0u8; 4][..], b"vide", &[0u8; 12], b"VideoHandler\0"].concat(),
            ),
            boxed(b"minf", &minf),
        ]
        .concat();
        let tkhd = [
            be32(&[0, 0, 1, 0, movie_duration, 0, 0]), // times, track 1, reserved, duration, reserved
            vec![0u8; 8],                              // layer, group, volume, reserved
            be32(&MATRIX),
            be32(&[u32::from(self.width) << 16, u32::from(self.height) << 16]),
        ]
        .concat();
        let trak = [full(b"tkhd", 0, 3, &tkhd), boxed(b"mdia", &mdia)].concat();
        let mvhd = [
            be32(&[0, 0, 1000, movie_duration, 0x0001_0000]), // times, timescale, duration, rate
            vec![0x01, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],   // volume, reserved
            be32(&MATRIX),
            vec![0u8; 24],
            be32(&[2]), // next track id
        ]
        .concat();
        let moov = boxed(
            b"moov",
            &[full(b"mvhd", 0, 0, &mvhd), boxed(b"trak", &trak)].concat(),
        );

        [ftyp, mdat_header, self.data, moov].concat()
    }
}

/// The `av1C` record of the stream whose temporal unit `unit` carries its
/// sequence header: the four bytes the binding derives from it, then the
/// sequence header itself as the record's config OBU. For an encoder that
/// hands out its bitstream and not its record.
pub fn config_of(unit: &[u8]) -> Result<Vec<u8>, Mp4Error> {
    let obu = sequence_header(unit)?;
    let header = 1 + usize::from(obu[0] & 0x04 != 0);
    let (payload, start) = payload_of(obu, header)?;
    let seq = parse_sequence(&obu[start..start + payload])?;
    let mut record = vec![
        0x81,
        seq.profile << 5 | seq.level,
        seq.tier << 7
            | seq.high_bitdepth << 6
            | seq.twelve_bit << 5
            | seq.monochrome << 4
            | seq.subsampling_x << 3
            | seq.subsampling_y << 2
            | seq.chroma_position,
        0,
    ];
    record.extend_from_slice(obu);
    Ok(record)
}

const SEQUENCE_HEADER: u8 = 1;

/// The OBU's payload size and where it starts, `header` bytes in.
fn payload_of(obu: &[u8], header: usize) -> Result<(usize, usize), Mp4Error> {
    if obu[0] & 0x02 == 0 {
        return Ok((obu.len() - header, header));
    }
    let (size, read) = leb128(&obu[header..])?;
    let start = header + read;
    if start + size > obu.len() {
        return Err(Mp4Error::BadAv1c("an OBU past the end"));
    }
    Ok((size, start))
}

fn leb128(bytes: &[u8]) -> Result<(usize, usize), Mp4Error> {
    let mut value = 0usize;
    for (i, byte) in bytes.iter().take(8).enumerate() {
        value |= usize::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Ok((value, i + 1));
        }
    }
    Err(Mp4Error::BadAv1c("a size that does not end"))
}

/// The sequence header OBU of `unit`, whole.
fn sequence_header(mut unit: &[u8]) -> Result<&[u8], Mp4Error> {
    while let Some(&first) = unit.first() {
        if first & 0x02 == 0 {
            // No size field: the OBU is all that is left.
            return if (first >> 3) & 0x0f == SEQUENCE_HEADER {
                Ok(unit)
            } else {
                Err(Mp4Error::BadAv1c("no sequence header"))
            };
        }
        let header = 1 + usize::from(first & 0x04 != 0);
        if unit.len() < header + 1 {
            break;
        }
        let (size, start) = payload_of(unit, header)?;
        let (obu, rest) = unit.split_at(start + size);
        if (first >> 3) & 0x0f == SEQUENCE_HEADER {
            return Ok(obu);
        }
        unit = rest;
    }
    Err(Mp4Error::BadAv1c("no sequence header"))
}

/// What the record says of a sequence.
#[derive(Debug, Default, PartialEq, Eq)]
struct Sequence {
    profile: u8,
    level: u8,
    tier: u8,
    high_bitdepth: u8,
    twelve_bit: u8,
    monochrome: u8,
    subsampling_x: u8,
    subsampling_y: u8,
    chroma_position: u8,
}

/// Bits read most significant first.
struct Bits<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Bits<'_> {
    fn f(&mut self, n: u32) -> Result<u64, Mp4Error> {
        let mut value = 0u64;
        for _ in 0..n {
            let byte = self
                .bytes
                .get(self.at / 8)
                .ok_or(Mp4Error::BadAv1c("a sequence header cut short"))?;
            value = value << 1 | u64::from(byte >> (7 - self.at % 8) & 1);
            self.at += 1;
        }
        Ok(value)
    }

    fn flag(&mut self) -> Result<bool, Mp4Error> {
        Ok(self.f(1)? == 1)
    }

    fn uvlc(&mut self) -> Result<(), Mp4Error> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            if zeros >= 32 {
                return Err(Mp4Error::BadAv1c("an unending code"));
            }
        }
        self.f(zeros)?;
        Ok(())
    }
}

/// The sequence header's fields up to its colour (AV1 5.5), keeping what
/// the record says.
fn parse_sequence(payload: &[u8]) -> Result<Sequence, Mp4Error> {
    let mut b = Bits {
        bytes: payload,
        at: 0,
    };
    let mut seq = Sequence {
        profile: b.f(3)? as u8,
        ..Sequence::default()
    };
    let _still = b.flag()?;
    let reduced = b.flag()?;
    let order_hint;
    if reduced {
        seq.level = b.f(5)? as u8;
        order_hint = false;
    } else {
        let mut decoder_model = false;
        let mut buffer_delay = 0;
        if b.flag()? {
            // timing_info
            b.f(32)?;
            b.f(32)?;
            if b.flag()? {
                b.uvlc()?;
            }
            decoder_model = b.flag()?;
            if decoder_model {
                buffer_delay = b.f(5)? as u32 + 1;
                b.f(32)?;
                b.f(5)?;
                b.f(5)?;
            }
        }
        let display_delay = b.flag()?;
        let points = b.f(5)? + 1;
        for i in 0..points {
            b.f(12)?;
            let level = b.f(5)? as u8;
            let tier = if level > 7 { b.f(1)? as u8 } else { 0 };
            if i == 0 {
                seq.level = level;
                seq.tier = tier;
            }
            if decoder_model && b.flag()? {
                b.f(buffer_delay)?;
                b.f(buffer_delay)?;
                b.f(1)?;
            }
            if display_delay && b.flag()? {
                b.f(4)?;
            }
        }
        // Read below, past the frame size.
        order_hint = true;
    }
    let width_bits = b.f(4)? as u32 + 1;
    let height_bits = b.f(4)? as u32 + 1;
    b.f(width_bits)?;
    b.f(height_bits)?;
    if !reduced && b.flag()? {
        b.f(4)?;
        b.f(3)?;
    }
    b.f(3)?; // 128x128 superblocks, filter intra, intra edge filter
    if order_hint {
        b.f(4)?; // interintra, masked compound, warped motion, dual filter
        let enabled = b.flag()?;
        if enabled {
            b.f(2)?; // jnt_comp, ref_frame_mvs
        }
        let screen_content = if b.flag()? { 2 } else { b.f(1)? };
        if screen_content > 0 && !b.flag()? {
            b.f(1)?;
        }
        if enabled {
            b.f(3)?;
        }
    }
    b.f(3)?; // superres, cdef, restoration
             // color_config
    seq.high_bitdepth = b.f(1)? as u8;
    if seq.profile == 2 && seq.high_bitdepth == 1 {
        seq.twelve_bit = b.f(1)? as u8;
    }
    seq.monochrome = if seq.profile == 1 { 0 } else { b.f(1)? as u8 };
    let (mut primaries, mut transfer, mut matrix) = (2, 2, 2);
    if b.flag()? {
        primaries = b.f(8)?;
        transfer = b.f(8)?;
        matrix = b.f(8)?;
    }
    if seq.monochrome == 1 {
        seq.subsampling_x = 1;
        seq.subsampling_y = 1;
        return Ok(seq);
    }
    if primaries == 1 && transfer == 13 && matrix == 0 {
        // sRGB: 4:4:4, full range, nothing more said.
        return Ok(seq);
    }
    b.f(1)?; // color_range
    match seq.profile {
        0 => (seq.subsampling_x, seq.subsampling_y) = (1, 1),
        1 => {}
        _ if seq.twelve_bit == 1 => {
            seq.subsampling_x = b.f(1)? as u8;
            if seq.subsampling_x == 1 {
                seq.subsampling_y = b.f(1)? as u8;
            }
        }
        _ => seq.subsampling_x = 1,
    }
    if seq.subsampling_x == 1 && seq.subsampling_y == 1 {
        seq.chroma_position = b.f(2)? as u8;
    }
    Ok(seq)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Walks the boxes at one level: (kind, body).
    fn boxes(mut bytes: &[u8]) -> Vec<(String, &[u8])> {
        let mut out = Vec::new();
        while bytes.len() >= 8 {
            let size32 = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
            let kind = String::from_utf8_lossy(&bytes[4..8]).to_string();
            let (header, size) = match size32 {
                1 => (
                    16,
                    u64::from_be_bytes(bytes[8..16].try_into().expect("largesize")) as usize,
                ),
                n => (8, n),
            };
            out.push((kind, &bytes[header..size]));
            bytes = &bytes[size..];
        }
        out
    }

    fn find<'a>(bytes: &'a [u8], path: &[&str]) -> &'a [u8] {
        let mut at = bytes;
        for kind in path {
            at = boxes(at)
                .into_iter()
                .find(|(k, _)| k == kind)
                .unwrap_or_else(|| panic!("no {kind} box"))
                .1;
        }
        at
    }

    /// Bits written most significant first, for a made-up header.
    #[derive(Default)]
    struct Writer {
        bits: Vec<bool>,
    }

    impl Writer {
        fn put(&mut self, value: u64, n: u32) -> &mut Self {
            for i in (0..n).rev() {
                self.bits.push(value >> i & 1 == 1);
            }
            self
        }
        fn bytes(&self) -> Vec<u8> {
            self.bits
                .chunks(8)
                .map(|c| {
                    c.iter()
                        .enumerate()
                        .fold(0u8, |b, (i, on)| b | u8::from(*on) << (7 - i))
                })
                .collect()
        }
    }

    /// A main-profile 8-bit 4:2:0 header as an encoder writes one: no timing
    /// info, one operating point at level 4.0, order hints on, colour said.
    fn header() -> Vec<u8> {
        let mut w = Writer::default();
        w.put(0, 3).put(0, 1).put(0, 1); // profile, still, reduced
        w.put(0, 1).put(0, 1).put(0, 5); // timing, display delay, 1 point
        w.put(0, 12).put(8, 5).put(0, 1); // idc, level 8, tier
        w.put(10, 4).put(9, 4).put(639, 11).put(359, 10); // size
        w.put(0, 1); // frame ids
        w.put(0b011, 3).put(0b1111, 4).put(1, 1).put(0b11, 2); // tools, order hint
        w.put(1, 1).put(1, 1); // screen content chosen, integer mv chosen
        w.put(6, 3); // order hint bits
        w.put(0b011, 3); // superres, cdef, restoration
        w.put(0, 1).put(0, 1); // 8-bit, not monochrome
        w.put(1, 1).put(1, 8).put(1, 8).put(1, 8); // BT.709
        w.put(0, 1).put(0, 2); // limited range, chroma position
        w.put(1, 1); // trailing bit
        w.bytes()
    }

    /// The record of a stream as its encoder hands out the first temporal
    /// unit: the temporal delimiter, then the sequence header OBU.
    #[test]
    fn the_record_is_derived_from_the_sequence_header() {
        let payload = header();
        let obu = [&[0x0a, payload.len() as u8][..], &payload].concat();
        let unit = [&TEMPORAL_DELIMITER[..], &obu, &[0x32, 0x01, 0xff]].concat();
        let record = config_of(&unit).expect("record");
        assert_eq!(record[..4], [0x81, 0x08, 0x0c, 0x00]);
        assert_eq!(&record[4..], obu.as_slice());
        assert!(Av1Writer::new(640, 360, 30, 512, &record).is_ok());
        assert!(config_of(&[0x12, 0x00, 0x32, 0x01, 0xff]).is_err());
        assert!(config_of(&[0x0a, 0x05, 0x00]).is_err(), "cut short");
    }

    const STBL: [&str; 4] = ["moov", "trak", "mdia", "minf"];

    #[test]
    fn the_file_holds_its_samples_where_its_tables_say() {
        let mut w = Av1Writer::new(640, 360, 30, 512, &[0x81, 0x05, 0x0c, 0x00]).expect("writer");
        w.push(&[0x12, 0x00, 0x0a, 0x01, 0xaa], true); // delimiter stripped
        w.push(&[0x32, 0x02, 0xbb, 0xcc], false);
        w.push(&[0x32, 0x01, 0xdd], true);
        let file = w.finish();

        let top: Vec<String> = boxes(&file).into_iter().map(|(k, _)| k).collect();
        assert_eq!(top, ["ftyp", "mdat", "moov"]);
        assert_eq!(
            find(&file, &["mdat"]),
            [0x0a, 0x01, 0xaa, 0x32, 0x02, 0xbb, 0xcc, 0x32, 0x01, 0xdd]
        );

        let stbl = find(find(&file, &STBL), &["stbl"]);
        let u32_at =
            |b: &[u8], at: usize| u32::from_be_bytes(b[at..at + 4].try_into().expect("u32"));
        let stsz = find(stbl, &["stsz"]);
        assert_eq!(
            (
                u32_at(stsz, 8),
                u32_at(stsz, 12),
                u32_at(stsz, 16),
                u32_at(stsz, 20)
            ),
            (3, 3, 4, 3)
        );
        let stss = find(stbl, &["stss"]);
        assert_eq!(
            (u32_at(stss, 4), u32_at(stss, 8), u32_at(stss, 12)),
            (2, 1, 3)
        );
        // The one chunk offset points at the first sample's first byte.
        let co64 = find(stbl, &["co64"]);
        let offset = u64::from_be_bytes(co64[8..16].try_into().expect("offset")) as usize;
        assert_eq!(&file[offset..offset + 3], [0x0a, 0x01, 0xaa]);
        // 3 frames of 512 ticks at 30 × 512 per second.
        let stts = find(stbl, &["stts"]);
        assert_eq!((u32_at(stts, 8), u32_at(stts, 12)), (3, 512));
        let mdhd = find(&file, &["moov", "trak", "mdia", "mdhd"]);
        assert_eq!((u32_at(mdhd, 12), u32_at(mdhd, 16)), (30 * 512, 3 * 512));

        // The sample entry is av01, at the film's size, carrying the record.
        let stsd = find(stbl, &["stsd"]);
        let (kind, entry) = boxes(&stsd[8..]).remove(0);
        assert_eq!(kind, "av01");
        assert_eq!(
            (&entry[24..26], &entry[26..28]),
            (&640u16.to_be_bytes()[..], &360u16.to_be_bytes()[..])
        );
        assert_eq!(find(&entry[78..], &["av1C"]), [0x81, 0x05, 0x0c, 0x00]);
    }

    #[test]
    fn a_record_that_is_not_one_is_refused() {
        assert!(Av1Writer::new(64, 64, 30, 512, &[0x01, 0x64, 0x00]).is_err());
        assert!(Av1Writer::new(64, 64, 30, 512, &[]).is_err());
    }
}
