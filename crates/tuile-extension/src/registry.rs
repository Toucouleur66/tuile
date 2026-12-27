// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The uses a scene makes of a host's extensions.

use std::sync::Arc;

use crate::canonical::Digest;
use crate::{
    BakedRows, Extension, FilmRecord, Heights, InPack, Instance, Manifest, Needs, Params, Recorded,
    Refusal, Rows, Setup, Span, Textures,
};

/// One use of an extension: what a layer of a scene states of it.
#[derive(Clone)]
pub struct Used {
    pub extension: Arc<dyn Extension>,
    /// Its parameters, held to the declaration when the use is registered.
    pub with: Params,
}

impl Used {
    /// This one with its parameters held to the declaration, those left out
    /// at their defaults.
    pub(crate) fn checked(self) -> Result<Self, Refusal> {
        let manifest = self.extension.manifest();
        let with = self.with.checked(&manifest.params);
        let with = with.map_err(|why| manifest.refusal(why))?;
        Ok(Self { with, ..self })
    }
}

/// A use as it is registered: what it asked for, and what of that it was
/// given.
#[derive(Clone)]
pub struct Held {
    used: Used,
    needs: Needs,
    rows: Option<BakedRows>,
    heights: Vec<Heights>,
}

/// The uses, checked, in the order they are drawn.
#[derive(Clone, Default)]
pub struct Registry(Vec<Held>);

impl Registry {
    /// Held to every rule of the contract, or refused naming the extension:
    /// its declarations, a prefix that is its own, its parameters. Each is
    /// asked here, once, what it needs over the pictures of `span`.
    pub fn of(uses: Vec<Used>, span: &Span) -> Result<Self, Refusal> {
        for (i, used) in uses.iter().enumerate() {
            let manifest = used.extension.manifest();
            manifest.check()?;
            let mut before = uses[..i].iter().map(|other| other.extension.manifest());
            // Several uses of one extension are one manifest.
            let clashes = |other: &&Manifest| other.shares_a_name(manifest) && *other != manifest;
            if let Some(other) = before.find(clashes) {
                return Err(manifest.clash(other));
            }
        }
        let held = uses.into_iter().map(|used| Held::of(used, span));
        held.collect::<Result<_, _>>().map(Self)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn uses(&self) -> &[Held] {
        &self.0
    }

    /// The uses, to be given what they need.
    pub fn uses_mut(&mut self) -> &mut [Held] {
        &mut self.0
    }

    pub fn manifests(&self) -> impl Iterator<Item = &Manifest> {
        self.0.iter().map(Held::manifest)
    }

    /// What a film keeps of them: known before a tile is baked or a GPU is
    /// set up, once every use that reads rows was given them.
    pub fn record(&self) -> Result<FilmRecord, Refusal> {
        let mut pack = Vec::new();
        for held in &self.0 {
            pack.extend(held.in_pack()?);
        }
        // The order they are drawn in is no part of what is baked.
        pack.sort();
        pack.dedup();
        Ok(FilmRecord {
            pack,
            drawn: self.0.iter().map(Held::recorded).collect(),
        })
    }
}

impl Held {
    fn of(used: Used, span: &Span) -> Result<Self, Refusal> {
        let used = used.checked()?;
        let needs = used.extension.needs(&used.with, span);
        needs
            .check()
            .map_err(|why| used.extension.manifest().refusal(why))?;
        Ok(Self {
            used,
            needs,
            rows: None,
            heights: Vec::new(),
        })
    }

    pub fn used(&self) -> &Used {
        &self.used
    }

    pub fn manifest(&self) -> &Manifest {
        self.used.extension.manifest()
    }

    pub fn needs(&self) -> &Needs {
        &self.needs
    }

    /// Keeps, for every picture of a film, the rows `sources` has now of
    /// what this use needs. Refused where it has not one of them.
    pub fn bake_rows(&mut self, sources: &dyn Rows) -> Result<(), Refusal> {
        let names: Vec<&str> = self.needs.rows.iter().map(String::as_str).collect();
        if let Some(missing) = names.iter().find(|n| sources.rows(n).is_none()) {
            let why = Refusal(format!("its layer names no source `{missing}`"));
            return Err(self.manifest().refusal(why));
        }
        self.rows = Some(BakedRows::of(sources, &names));
        Ok(())
    }

    /// The rows kept for it: what its instance reads in a film, through
    /// `FrameContext::rows`.
    pub fn rows(&self) -> Option<&BakedRows> {
        self.rows.as_ref()
    }

    /// The relief it asked for, in the order it asked.
    pub fn give_heights(&mut self, heights: Vec<Heights>) -> Result<(), Refusal> {
        Heights::answer(&heights, &self.needs).map_err(|why| self.manifest().refusal(why))?;
        self.heights = heights;
        Ok(())
    }

    /// The instance, and the texels of the textures it declared.
    pub fn instance(&self) -> Result<(Box<dyn Instance>, Textures), Refusal> {
        let manifest = self.manifest();
        let named = |why: Refusal| manifest.refusal(why);
        Heights::answer(&self.heights, &self.needs).map_err(named)?;
        let mut textures = Textures::default();
        let mut setup = Setup {
            params: &self.used.with,
            heights: &self.heights,
            textures: &mut textures,
        };
        let instance = self.used.extension.instance(&mut setup).map_err(named)?;
        let declared = manifest.pass.as_ref().map_or(&[][..], |p| &p.textures);
        textures.check(declared).map_err(named)?;
        Ok((instance, textures))
    }

    /// What it changes of the pack, if anything.
    fn in_pack(&self) -> Result<Option<InPack>, Refusal> {
        if self.needs.is_empty() {
            return Ok(None);
        }
        let rows = match (&self.rows, self.needs.rows.is_empty()) {
            (_, true) => None,
            (Some(rows), false) => Some(rows.digest().to_string()),
            (None, false) => {
                let why = Refusal("the rows it reads are not baked yet".to_owned());
                return Err(self.manifest().refusal(why));
            }
        };
        Ok(Some(InPack {
            id: self.manifest().id.clone().into_owned(),
            needs: self.needs.digest().to_string(),
            rows,
        }))
    }

    fn recorded(&self) -> Recorded {
        let manifest = self.manifest();
        Recorded {
            id: manifest.id.clone().into_owned(),
            version: manifest.version,
            manifest: manifest.digest().to_string(),
            params: Digest::of(&self.used.with).to_string(),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        Bounds, FrameContext, FrameOut, HeightsAsked, ParamDecl, ParamValue, Readiness, Row,
        Version,
    };

    /// Shapes that stand on the relief under them and are read from rows.
    pub(crate) struct Spans(Manifest);

    struct Still;

    impl Instance for Still {
        fn frame(&mut self, _: &FrameContext<'_>, _: &mut FrameOut<'_>) -> Readiness {
            Readiness::Ready
        }
    }

    impl Spans {
        pub(crate) fn named(id: &'static str, prefix: &'static str) -> Self {
            Self(Manifest {
                id: id.into(),
                version: Version(1, 2, 3),
                prefix: prefix.into(),
                params: vec![
                    ParamDecl::number("width").above(0.0).default(&[2.0]),
                    ParamDecl::number("level").at_least(0.0).default(&[0.0]),
                ]
                .into(),
                geometry: true,
                pass: None,
                scales: false,
            })
        }

        fn used(self, with: Params) -> Used {
            Used {
                extension: Arc::new(self),
                with,
            }
        }
    }

    impl Extension for Spans {
        fn manifest(&self) -> &Manifest {
            &self.0
        }

        /// Nothing at level zero, which stands for a use that reads nothing.
        fn needs(&self, params: &Params, span: &Span) -> Needs {
            let level = params.number("level") as u32;
            if level == 0 {
                return Needs::default();
            }
            let north = span.last.map_or(0.1, |last| 0.1 + last.shown_s * 1e-3);
            Needs {
                heights: vec![HeightsAsked {
                    bounds: Bounds {
                        west: 0.0,
                        south: 0.0,
                        east: 0.1,
                        north,
                    },
                    level,
                }],
                rows: vec!["huts".to_owned()],
            }
        }

        fn instance(&self, setup: &mut Setup<'_>) -> Result<Box<dyn Instance>, Refusal> {
            assert_eq!(
                setup.heights.is_empty(),
                setup.params.number("level") == 0.0
            );
            Ok(Box::new(Still))
        }
    }

    struct Huts(Vec<Row>);

    impl Rows for Huts {
        fn rows(&self, source: &str) -> Option<&[Row]> {
            (source == "huts").then_some(self.0.as_slice())
        }

        fn version(&self, _: &str) -> u64 {
            0
        }
    }

    fn huts(count: usize) -> Huts {
        Huts(vec![Row::new(); count])
    }

    fn with(width: f64, level: f64) -> Params {
        let number = ParamValue::Number;
        Params::stated([("width", number(width)), ("level", number(level))])
    }

    fn spans(with: Params) -> Used {
        Spans::named("example.spans", "spans").used(with)
    }

    fn film(seconds: f64) -> Span {
        let first = crate::Clock::default();
        let last = crate::Clock {
            shown_s: seconds,
            ..first
        };
        Span {
            first,
            last: Some(last),
        }
    }

    fn recorded(uses: Vec<Used>, span: &Span, sources: &dyn Rows) -> FilmRecord {
        let mut registry = Registry::of(uses, span).expect("sound");
        for held in registry.uses_mut() {
            held.bake_rows(sources).expect("its rows");
        }
        registry.record().expect("a record")
    }

    /// What is only drawn differently names another film of the same pack;
    /// what is read of the scene names another pack.
    #[test]
    fn a_record_tells_what_is_baked_from_what_is_drawn() {
        let ten = film(10.0);
        let made = recorded(vec![spans(with(2.0, 12.0))], &ten, &huts(1));
        let wider = recorded(vec![spans(with(3.0, 12.0))], &ten, &huts(1));
        assert_eq!(wider.pack_digest(), made.pack_digest());
        assert_ne!(wider.drawn_digest(), made.drawn_digest());
        let others = [
            recorded(vec![spans(with(2.0, 13.0))], &ten, &huts(1)),
            recorded(vec![spans(with(2.0, 12.0))], &film(20.0), &huts(1)),
            recorded(vec![spans(with(2.0, 12.0))], &ten, &huts(2)),
        ];
        for other in others {
            assert_ne!(other.pack_digest(), made.pack_digest(), "{other:?}");
        }
        let text = serde_json::to_string(&made).expect("JSON");
        let read: FilmRecord = serde_json::from_str(&text).expect("reads back");
        assert_eq!(read, made);
    }

    /// A film with no extension, or whose extensions read nothing of the
    /// scene, keeps its pack's name.
    #[test]
    fn nothing_used_adds_nothing_to_a_name() {
        let none = recorded(Vec::new(), &film(10.0), &());
        assert_eq!((none.pack_digest(), none.drawn_digest()), (None, None));
        assert!(none.is_empty());
        let plain = recorded(vec![spans(with(2.0, 0.0))], &film(10.0), &());
        assert_eq!(plain.pack_digest(), None);
        assert!(plain.drawn_digest().is_some());
    }

    /// A parameter left out and the same one stated at its default are one
    /// film.
    #[test]
    fn a_default_stated_is_the_default() {
        let live = Span::default();
        let stated = recorded(vec![spans(with(2.0, 0.0))], &live, &());
        assert_eq!(recorded(vec![spans(Params::default())], &live, &()), stated);
    }

    /// The order things are drawn in is of the film, and not of its pack.
    #[test]
    fn the_order_of_drawing_bakes_nothing_again() {
        let uses = |levels: [f64; 2]| levels.map(|level| spans(with(2.0, level))).to_vec();
        let one = recorded(uses([12.0, 13.0]), &film(10.0), &huts(1));
        let other = recorded(uses([13.0, 12.0]), &film(10.0), &huts(1));
        assert_eq!(one.pack.len(), 2);
        assert_eq!(one.pack_digest(), other.pack_digest());
        assert_ne!(one.drawn_digest(), other.drawn_digest());
    }

    /// Nothing is named, nor any instance made, before a use has what it
    /// needs; each refusal names the extension.
    #[test]
    fn a_use_without_what_it_needs_is_refused_by_name() {
        let mut registry = Registry::of(vec![spans(with(2.0, 12.0))], &film(10.0)).expect("sound");
        let mut refusals = vec![
            registry.record().err().expect("no rows yet"),
            registry.uses()[0].instance().err().expect("no heights yet"),
        ];
        let held = &mut registry.uses_mut()[0];
        refusals.push(held.bake_rows(&()).expect_err("no such source"));
        refusals.push(held.give_heights(Vec::new()).expect_err("none given"));
        for why in refusals {
            assert!(why.0.contains("example.spans"), "{why}");
        }
        let asked = held.needs().heights[0];
        let level_ground = Heights {
            asked,
            posts: [2, 2],
            metres: vec![0.0; 4],
        };
        held.give_heights(vec![level_ground])
            .expect("what it asked");
        held.bake_rows(&huts(1)).expect("its rows");
        assert!(held.instance().is_ok());
        assert_eq!(
            held.rows().and_then(|r| r.rows("huts")).map(<[Row]>::len),
            Some(1)
        );
        assert!(registry.record().is_ok());
    }

    /// Two uses of one extension are taken; two extensions of one prefix
    /// are not.
    #[test]
    fn a_prefix_is_one_extensions() {
        let live = Span::default();
        let twice = vec![spans(Params::default()), spans(with(3.0, 0.0))];
        assert!(Registry::of(twice, &live).is_ok());
        let other = Spans::named("example.huts", "spans").used(Params::default());
        let why = Registry::of(vec![spans(Params::default()), other], &live);
        assert!(why.err().expect("a clash").0.contains("example.huts"));
    }
}
