// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A frame range baked into a pack, from poses given one at a time.
//!
//! The binary bakes a tape: every pose known before the first frame. A caller
//! that decides each pose against the ground — lifting a camera out of a hill
//! it would otherwise sit in — cannot write that tape first without converging
//! every frame twice, once to decide and once to bake. [`bake_frames`] takes a
//! [`PoseSource`] instead: the source is handed the session, may converge on
//! views of its own, and returns the pose; the frame is baked on the ground it
//! just loaded. A tape is one such source ([`Poses`]), and the binary's bake is
//! exactly that.
//!
//! # The scene's name
//!
//! A pack is named by the poses it was baked from ([`digest_of_scene`]). When
//! they are known up front the caller names the scene itself
//! ([`SceneName::Given`]); when they are decided during the bake the name is
//! taken over the poses actually baked, once the last one is in
//! ([`SceneName::OfPoses`]).

use std::path::Path;
use std::time::Instant;

use tuile_pack::PackWriter;

use crate::progress::{Lane, Phase};
use crate::stages::{InOrder, Order, Ready, Selecting, Took};
use crate::{GlobeConfig, Session};
use tuile_tile_server::waits::waiting;

#[cfg(test)]
pub(crate) use crate::stages::night_entry;
pub use crate::stages::{
    baked_tile, digest_of_scene, packed_tile, PackContent, PackedMirror, SceneName,
};

/// Where the poses of a bake come from, one frame at a time.
pub trait PoseSource {
    /// The pose to bake as frame `number`. `session` is the bake's own: a
    /// source may converge on views of its own before it decides, and the
    /// frame is then baked on the ground those left resident.
    fn pose(&mut self, number: u32, session: &mut Session) -> Result<tuile_tape::Frame, String>;

    /// The poses of frames `numbers`, as far as they are known before their
    /// turn: the frames a bake announces ahead of the one it converges
    /// ([`Session::ahead`]). None by default; a pose given here has to be
    /// the one [`Self::pose`] will give.
    fn ahead(&mut self, numbers: std::ops::Range<u32>) -> Vec<tuile_tape::Frame> {
        let _ = numbers;
        Vec::new()
    }

    /// The sun of frame `number`, a unit vector toward it from the Earth's
    /// centre: the frame then selects, with the tiles its camera sees, the
    /// ones that cast a shadow into it
    /// ([`tuile_core::traversal::ViewState::casting`]), so that the sun's
    /// map holds the relief between the sun and the ground seen whether or
    /// not it is on screen. None by default: the camera's view alone, as
    /// for a film without shadows.
    fn sun(&mut self, number: u32) -> Option<glam::DVec3> {
        let _ = number;
        None
    }
}

/// Poses known in advance: frame `n` is `self.0[n - 1]`.
pub struct Poses<'a>(pub &'a [tuile_tape::Frame]);

impl PoseSource for Poses<'_> {
    fn pose(&mut self, number: u32, _session: &mut Session) -> Result<tuile_tape::Frame, String> {
        number
            .checked_sub(1)
            .and_then(|i| self.0.get(i as usize))
            .copied()
            .ok_or_else(|| format!("frame {number} is past the {} poses given", self.0.len()))
    }

    fn ahead(&mut self, numbers: std::ops::Range<u32>) -> Vec<tuile_tape::Frame> {
        numbers
            .filter_map(|n| {
                n.checked_sub(1)
                    .and_then(|i| self.0.get(i as usize))
                    .copied()
            })
            .collect()
    }
}

/// One bake of a frame range.
pub struct BakeFrames<'a> {
    pub first: u32,
    pub last: u32,
    pub viewport: (f64, f64),
    pub out: &'a Path,
    pub scene: SceneName,
    /// How the selection was culled, written into the pack.
    pub culling: &'a str,
    /// What the pack carries for its tiles, and the tile store's layers its
    /// references are into.
    pub content: &'a PackContent,
    pub packed: &'a PackedMirror,
}

impl BakeFrames<'_> {
    /// What is baked, apart from where it is written.
    fn order(&self) -> Order<'_> {
        Order {
            first: self.first,
            last: self.last,
            viewport: self.viewport,
            scene: &self.scene,
            culling: self.culling,
            content: self.content,
            packed: self.packed,
        }
    }
}

/// What a bake produced.
#[derive(Debug)]
pub struct BakeOutcome {
    pub scene: String,
    /// The poses baked, frame `first` first.
    pub poses: Vec<tuile_tape::Frame>,
    /// What each frame converged on ([`Session::selection_digest`]), frame
    /// `first` first: two bakes that agree on these selected the same tiles
    /// every frame.
    pub selections: Vec<u64>,
    pub bytes: u64,
}

/// How many frames may be selected and not yet written: the most frames'
/// tiles a bake holds at once beyond the one being written.
const WRITE_LEAD: usize = 8;

/// Bakes `job.first..=job.last` into `job.out`, asking `source` for each pose.
///
/// # Three stages
///
/// Each frame's pose is decided and its selection converged here, frame
/// after frame — the one thing that has to happen in order, since a frame
/// selects against what the frames before it chose. Its tiles are then made
/// ready for the pack (a drape composed and encoded, for a pack that
/// carries its tiles) on the rayon pool, while the next frame converges;
/// and a writer takes the frames in order, whichever was made ready first.
///
/// What the pack holds is decided where the order is: a tile is new to the
/// pack if no frame before it, nor any tile before it in its frame, has
/// the same tile and drape — exactly what the writer will find
/// (`FrameWriter::push_known`) — so only new tiles are made ready, and the
/// loader is told the pack holds them ([`PackedMirror`]) as soon as their
/// frame is selected, as it was told when frames were written one by one.
/// The pack is the one writing each frame in turn writes, byte for byte.
pub fn bake_frames(
    session: &mut Session,
    job: &BakeFrames<'_>,
    source: &mut dyn PoseSource,
) -> Result<BakeOutcome, String> {
    let mut selecting = Selecting::new(job.order().checked()?);
    let began = Instant::now();
    // Le blob part sur disque au fil de la cuisson, à côté du pack.
    //
    // Sans ça, une cuisson tient les tuiles décompressées, puis le blob
    // compressé, puis une troisième copie concaténant table et blob — trois
    // fois le pack fini, vivants au même instant, sur une machine qui porte
    // aussi le cache de tuiles. Le déversoir rend le pic indépendant de la
    // longueur : 1440 frames coûtent ce que coûtent 48.
    let spill = job.out.with_extension("blob.part");
    let frames = (job.last - job.first + 1) as usize;
    let metrics = tuile_core::metrics::metrics();

    let (writer, failed) = std::thread::scope(|scope| {
        let (ready, readied) = std::sync::mpsc::channel::<Ready>();
        // Frames selected and not yet written: one slot each.
        let (slot, freed) = std::sync::mpsc::sync_channel::<()>(WRITE_LEAD);
        let writer = scope.spawn(move || {
            write_in_order(job, &spill, readied, || {
                // Its slot, for a frame still to be selected.
                let _ = freed.recv();
            })
        });

        let mut failed: Option<String> = None;
        for number in job.first..=job.last {
            let progress = crate::progress::progress();
            progress.begin_frame(number, (number - job.first) as usize, frames);
            progress.enter(Lane::Main, Phase::Pose);
            let posing = Instant::now();
            let pose = {
                let _waiting = waiting("bake.pose", format!("frame {number}"));
                source.pose(number, session)
            };
            let pose_in = posing.elapsed();
            metrics.pose_seconds.record(pose_in);
            let pose = match pose {
                Ok(pose) => pose,
                Err(e) => {
                    failed = Some(format!("frame {number}: {e}"));
                    break;
                }
            };
            // The frames after it, announced while it converges.
            let index = (number - job.first) as usize;
            progress.set_position(pose.position);
            if let Some(coming) = crate::session::announced(index, frames) {
                progress.enter(Lane::Main, Phase::Announce);
                let at = |i: usize| job.first + i as u32;
                let poses = source.ahead(at(coming.start)..at(coming.end));
                let coming: Vec<_> = poses
                    .iter()
                    .enumerate()
                    .step_by(2)
                    .map(|(i, pose)| {
                        let sun = source.sun(at(coming.start + i));
                        crate::session::casting_view(pose, job.viewport, sun)
                    })
                    .collect();
                if let Err(e) = session.ahead(coming) {
                    failed = Some(format!("frame {number}: {e}"));
                    break;
                }
            }
            let at = Instant::now();
            let view = crate::session::casting_view(&pose, job.viewport, source.sun(number));
            let frame = match session.frame(vec![view]) {
                Ok(frame) => frame,
                Err(e) => {
                    failed = Some(format!("frame {number}: {e}"));
                    break;
                }
            };
            let selected_in = at.elapsed();
            metrics.bake_frame_seconds.record(selected_in);
            let to_ready = selecting.took(
                number,
                pose,
                frame,
                Took {
                    selected_in,
                    pose_in,
                },
            );
            // A slot, or wait for the writer to free one.
            progress.enter(Lane::Main, Phase::WriteSlot);
            let slot_sent = {
                let _waiting = waiting("bake.write-slot", format!("frame {number}"));
                slot.send(())
            };
            progress.enter(Lane::Main, Phase::Idle);
            if slot_sent.is_err() {
                break;
            }
            let ready = ready.clone();
            rayon::spawn(move || {
                let _ = ready.send(to_ready.make());
            });
        }
        drop(ready);
        drop(slot);
        crate::progress::progress().enter(Lane::Main, Phase::WriterJoin);
        let writer = {
            let _waiting = waiting("bake.writer-join", format!("{frames} frames"));
            writer
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
        };
        (writer, failed)
    });
    if let Some(failed) = failed {
        return Err(failed);
    }
    let mut writer = writer?.ok_or("no frame was baked")?;

    let scene = selecting.scene();
    writer.set_scene_digest(scene.clone());
    crate::progress::progress().enter(Lane::Main, Phase::FinishPack);
    let bytes = writer
        .finish_to(job.out)
        .map_err(|e| format!("writing {}: {e}", job.out.display()));
    crate::progress::progress().enter(Lane::Main, Phase::Idle);
    let bytes = bytes?;
    tracing::info!(
        scene,
        culling = job.culling,
        path = %job.out.display(),
        bytes,
        seconds = began.elapsed().as_secs_f64(),
        "BAKE-DONE"
    );
    Ok(BakeOutcome {
        scene,
        poses: selecting.poses,
        selections: selecting.selections,
        bytes,
    })
}

/// The writer's stage: frames as they are made ready, written in the order
/// of their numbers — each one as soon as every frame before it is.
fn write_in_order(
    job: &BakeFrames<'_>,
    spill: &Path,
    readied: impl IntoIterator<Item = Ready>,
    mut written: impl FnMut(),
) -> Result<Option<PackWriter>, String> {
    let mut pack = InOrder::new(job.order(), |scene, origin| {
        PackWriter::new(scene, origin, spill)
            .map_err(|e| format!("opening {}: {e}", spill.display()))
    });
    let progress = crate::progress::progress();
    progress.enter(Lane::Writer, Phase::WriterWait);
    for ready in readied {
        pack.take(ready);
        while pack.has_next() {
            progress.enter(Lane::Writer, Phase::Writing);
            pack.write_next()?;
            written();
        }
        progress.enter(Lane::Writer, Phase::WriterWait);
    }
    progress.enter(Lane::Writer, Phase::Idle);
    pack.done()
}

/// Tout ce qui décide du contenu d'un pack hors trajectoire, en une chaîne.
///
/// La traversée résolue, **et les sources**. Ce paramètre s'appelait
/// `traversal` et ne portait que la première, ce qui laissait passer deux
/// collisions mesurées le 17 septembre 2026 sur la même orbite :
///
/// * boost d'imagerie 1 et 2 → même digest `9fb2b0f3559debc6`. Le plafond
///   d'imagerie est un réglage du budget, pas de la traversée, donc
///   `exact_traversal` ne le voit pas : il entre par `budget_settings`.
/// * asset d'imagerie 2 (Bing) et 3954 (Sentinel) → même digest, pour la même
///   raison.
///
/// Composée en UN endroit pour la cuisson et `--verify`, parce que deux
/// compositions séparées finissent par diverger.
pub fn bake_settings(config: &GlobeConfig, resolved: &tuile_core::traversal::Config) -> String {
    format!(
        "{resolved:?}\nterrain={}\nimagery={:?}\n{}",
        config.terrain_asset_id,
        config.imagery_asset_id,
        crate::budget_settings(&crate::exact_budget(config.session.budget.clone())),
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tuile_pack::{BakedTile, TextureFormat};

    use super::*;
    use crate::stages::{drape_has_its_pixels, f32x2_le, f32x3_le, u32_le, Entry};
    use crate::{Frame, TileGeometry};

    #[test]
    fn a_drape_with_no_pixels_is_refused_and_nothing_else_is() {
        assert!(drape_has_its_pixels(0, false), "terrain with no imagery");
        assert!(drape_has_its_pixels(0, true), "a texture the tile owns");
        assert!(drape_has_its_pixels(0xdead, true), "a draped tile");
        assert!(
            !drape_has_its_pixels(0xdead, false),
            "a drape whose pixels are nowhere"
        );
    }

    #[test]
    fn vertices_are_written_little_endian_whatever_the_host_is() {
        assert_eq!(f32x3_le(&[[1.0, -2.0, 0.5]]), {
            let mut v = Vec::new();
            for c in [1.0f32, -2.0, 0.5] {
                v.extend_from_slice(&c.to_le_bytes());
            }
            v
        });
        assert_eq!(u32_le(&[1, 0x0102_0304]), vec![1, 0, 0, 0, 4, 3, 2, 1]);
        assert_eq!(f32x2_le(&[[0.0, 1.0]]).len(), 8);
    }

    /// A scene named after the fact is the name the pack carries, and a packed
    /// session has no heights to offer — only a live globe reads ground.
    #[test]
    fn a_scene_named_late_is_the_pack_s_name() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut writer =
            PackWriter::new(String::new(), [0.0; 3], dir.path().join("blob.part")).expect("writer");
        writer.frame(
            1,
            tuile_pack::BakedView {
                position: [1.0, 2.0, 3.0],
                direction: [0.0, 0.0, -1.0],
                up: [0.0, 1.0, 0.0],
                viewport_px: [540.0, 960.0],
                fovy_rad: std::f64::consts::FRAC_PI_4,
            },
            [],
        );
        writer.set_scene_digest("named-after-the-poses");
        let path = dir.path().join("p.tuilepack");
        writer.finish_to(&path).expect("pack");

        let bytes = std::fs::read(&path).expect("read");
        assert_eq!(
            tuile_pack::Pack::open(&bytes).expect("open").scene_digest(),
            "named-after-the-poses"
        );
        let session = Session::from_pack(&path, Some("named-after-the-poses"))
            .expect("the late name is the one a render checks");
        assert!(session.heights().is_none());
    }

    /// A pack that refers to the tile store is the same file, byte for byte,
    /// whether its tiles were finished with their pictures or by identity
    /// alone: nothing of a mesh or of a mosaic goes into it.
    #[test]
    fn a_pack_by_reference_is_the_same_bytes_without_the_pictures() {
        use crate::session::{finish_tile_as, tests::draped_content, Finish, TextureMemo};
        use tuile_core::source::TileId;

        let pack_of = |finish: Finish| -> Vec<u8> {
            let noted = tuile_planetary::Provenance::default();
            let memo = Arc::new(TextureMemo::default());
            let tiles: Vec<Arc<TileGeometry>> = [7u64, 8, 9]
                .into_iter()
                .map(|id| {
                    let tile = TileId(id);
                    let (level, x, y) = tile.terrain_coord();
                    let content = draped_content();
                    noted.fetched_terrain(
                        tuile_terrain::TileCoord::new(level, x, y),
                        content.local_origin_ecef.to_array(),
                        tuile_planetary::digest(&id.to_le_bytes()),
                    );
                    noted.fetched_imagery(content.imagery[0].coord, b"imagery bytes");
                    Arc::new(finish_tile_as(
                        &memo,
                        "t",
                        tile,
                        content,
                        256,
                        Some(&noted),
                        finish,
                    ))
                })
                .collect();
            let frame = Frame::with_memo("t", tiles, memo);
            let dir = tempfile::tempdir().expect("tempdir");
            let mut writer =
                PackWriter::new("scene".to_string(), [0.0; 3], dir.path().join("blob.part"))
                    .expect("writer")
                    .with_content(tuile_pack::Content::References, "terrain", "imagery");
            let mut open = writer.begin_frame(
                1,
                tuile_pack::BakedView {
                    position: [1.0, 2.0, 3.0],
                    direction: [0.0, 0.0, -1.0],
                    up: [0.0, 1.0, 0.0],
                    viewport_px: [540.0, 960.0],
                    fovy_rad: std::f64::consts::FRAC_PI_4,
                },
            );
            for (index, tile) in frame.tiles.iter().enumerate() {
                open.push(
                    packed_tile(&frame, index, tile, tuile_pack::Content::References)
                        .expect("a tile for the pack"),
                );
            }
            open.end();
            let path = dir.path().join("p.tuilepack");
            writer.finish_to(&path).expect("pack");
            std::fs::read(&path).expect("read")
        };
        let (with, without) = (pack_of(Finish::Pictures), pack_of(Finish::Identity));
        assert!(with.len() > 200, "a pack was written");
        assert_eq!(without, with);
    }

    /// A tile finished by identity has no mesh and no picture to embed: asked
    /// for a pack that carries its tiles, it is refused rather than stored
    /// empty.
    #[test]
    fn a_tile_finished_by_identity_cannot_go_into_a_pack_that_embeds() {
        use crate::session::{finish_tile_as, tests::draped_content, Finish, TextureMemo};
        let memo = Arc::new(TextureMemo::default());
        let tile = Arc::new(finish_tile_as(
            &memo,
            "t",
            tuile_core::source::TileId(7),
            draped_content(),
            256,
            None,
            Finish::Identity,
        ));
        let frame = Frame::with_memo("t", vec![Arc::clone(&tile)], memo);
        for content in [tuile_pack::Content::Embedded, tuile_pack::Content::Both] {
            assert!(
                packed_tile(&frame, 0, &tile, content).is_err(),
                "{content:?}"
            );
        }
        // And by reference it needs its references.
        assert!(packed_tile(&frame, 0, &tile, tuile_pack::Content::References).is_err());
    }

    /// Frame `number`'s tiles as the writer takes them: a tile of its own,
    /// and the tile of the frame before, which the pack holds by then.
    fn ready(number: u32) -> Ready {
        let tile = |id: u64| BakedTile {
            id,
            drape: 0,
            origin_ecef: [f64::from(number), 0.0, 0.0],
            positions: vec![number as u8; 36],
            normals: Vec::new(),
            uvs: Vec::new(),
            indices: vec![0, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0],
            vertex_count: 3,
            index_count: 3,
            base_color_factor: [1.0; 4],
            texture_format: TextureFormat::None,
            refs: None,
            texture: None,
        };
        let mut entries = vec![Entry::New(Box::new(tile(u64::from(number))), None)];
        if number > 1 {
            entries.push(Entry::Known {
                id: u64::from(number - 1),
                drape: 0,
                night: None,
            });
        }
        Ready {
            number,
            view: tuile_pack::BakedView {
                position: [f64::from(number), 2.0, 3.0],
                direction: [0.0, 0.0, -1.0],
                up: [0.0, 1.0, 0.0],
                viewport_px: [540.0, 960.0],
                fovy_rad: std::f64::consts::FRAC_PI_4,
            },
            origin: [1.0, 2.0, 3.0],
            entries: Ok(entries),
            selected: 2,
            reused: 1,
            selected_in: std::time::Duration::ZERO,
            pose_in: std::time::Duration::ZERO,
        }
    }

    /// The writer writes frame after frame whatever order they are made
    /// ready in: the pack of frames made ready backwards, or shuffled, is
    /// the pack of frames made ready in order — and a frame that refers to
    /// a tile of the frame before finds it there.
    #[test]
    fn frames_made_ready_in_any_order_are_written_in_theirs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let content = PackContent::embedded();
        let packed = PackedMirror::new();
        let pack_of = |order: &[u32]| -> Vec<u8> {
            let out = dir.path().join("p.tuilepack");
            let job = BakeFrames {
                first: 1,
                last: 6,
                viewport: (540.0, 960.0),
                out: &out,
                scene: SceneName::Given("scene".into()),
                culling: "full",
                content: &content,
                packed: &packed,
            };
            let mut written = 0;
            let writer = write_in_order(
                &job,
                &dir.path().join("blob.part"),
                order.iter().map(|n| ready(*n)),
                || written += 1,
            )
            .expect("written")
            .expect("a writer");
            assert_eq!(written, order.len());
            writer.finish_to(&out).expect("finished");
            std::fs::read(&out).expect("read")
        };
        let in_order = pack_of(&[1, 2, 3, 4, 5, 6]);
        assert!(pack_of(&[6, 5, 4, 3, 2, 1]) == in_order, "backwards");
        assert!(pack_of(&[2, 1, 4, 6, 3, 5]) == in_order, "shuffled");
        // A frame that never came is not written past.
        let dir_out = dir.path().join("q.tuilepack");
        let job = BakeFrames {
            first: 1,
            last: 3,
            viewport: (540.0, 960.0),
            out: &dir_out,
            scene: SceneName::Given("scene".into()),
            culling: "full",
            content: &content,
            packed: &packed,
        };
        assert!(write_in_order(
            &job,
            &dir.path().join("blob.part"),
            [1, 3].map(ready),
            || ()
        )
        .is_err());
    }

    #[test]
    fn the_mirror_answers_for_what_was_inserted_only() {
        let mirror = PackedMirror::new();
        let held = mirror.held_drape();
        assert!(!(held.0)(7, 9));
        mirror.hold(7, 9);
        assert!((held.0)(7, 9));
        assert!(!(held.0)(7, 10));
    }
}
