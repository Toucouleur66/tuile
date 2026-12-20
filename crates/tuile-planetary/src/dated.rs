// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A dated source, drawn at the scene's date.
//!
//! A source with a date dimension serves one imagery per vintage. Given the
//! scene's date, [`DatedImagery::at`] asks the dimension which vintage the
//! date draws ([`DateDimension::choose`]) and, only when that vintage is not
//! the one already drawn, switches the [`SwitchableImagery`] the globe holds
//! to it. The switch is the switch's: the new vintage's tiles are draped and
//! made active before the old ones are let go, so a date change never shows
//! a hole — for a frame the two may overlap, never gap.
//!
//! A date that draws no vintage (outside the pick rule's reach) keeps the
//! vintage drawn: ground that is not of the date is better than no ground,
//! and the answer says that no vintage matched.
//!
//! What is drawn is reported ([`Acquisition`]): the vintage's label, the
//! period the date was matched to and whether that period is the capture's
//! or the publication's — what a credit line shows.

use std::sync::{Arc, Mutex};

use tuile_catalogue::date::{Basis, DateDimension};
use tuile_catalogue::time::Period;
use tuile_core::raster::ImageryProvider;

use crate::switch::SwitchableImagery;

/// The vintage drawn, as a credit names it.
#[derive(Debug, Clone, PartialEq)]
pub struct Acquisition {
    /// Its index among the dimension's vintages.
    pub index: usize,
    pub label: String,
    /// The period the date was matched to.
    pub period: Period,
    pub basis: Basis,
    /// Whether the scene's date drew it; false when no vintage is within
    /// reach and this one is kept.
    pub matched: bool,
}

/// What [`DatedImagery::at`] did.
#[derive(Debug, Clone, PartialEq)]
pub enum Dated {
    /// The vintage drawn stays: the date draws it, or draws none.
    Kept(Acquisition),
    /// The globe was switched to another vintage, at this generation.
    Switched { now: Acquisition, generation: u64 },
}

impl Dated {
    /// The vintage drawn after the call.
    pub fn acquisition(&self) -> &Acquisition {
        match self {
            Self::Kept(a) | Self::Switched { now: a, .. } => a,
        }
    }
}

/// See the module.
pub struct DatedImagery {
    switch: SwitchableImagery,
    dimension: DateDimension,
    /// The imagery of each vintage, in the dimension's order.
    vintages: Vec<Arc<dyn ImageryProvider>>,
    drawn: Mutex<usize>,
}

impl DatedImagery {
    /// The vintages of `dimension`, each served by `imagery_of(index)`,
    /// opening on the one `at` draws (the last vintage when it draws none).
    /// The switch to hand the globe is [`Self::imagery`].
    pub fn new(
        dimension: DateDimension,
        at: f64,
        imagery_of: impl Fn(usize) -> Arc<dyn ImageryProvider>,
    ) -> Option<Self> {
        let count = dimension.vintages.len();
        let vintages: Vec<_> = (0..count).map(imagery_of).collect();
        let first = dimension
            .choose(at)
            .map_or(count.checked_sub(1)?, |c| c.index);
        Some(Self {
            switch: SwitchableImagery::new(Arc::clone(vintages.get(first)?)),
            dimension,
            vintages,
            drawn: Mutex::new(first),
        })
    }

    /// The imagery the globe drapes: one switch, every vintage behind it.
    pub fn imagery(&self) -> SwitchableImagery {
        self.switch.clone()
    }

    /// The vintage drawn.
    pub fn drawn(&self, at: f64) -> Acquisition {
        let index = *self.drawn.lock().expect("dated imagery");
        self.acquisition(index, at)
    }

    /// Draws the vintage the scene's date `at` (Unix seconds) draws: see
    /// the module.
    pub fn at(&self, at: f64) -> Dated {
        let mut drawn = self.drawn.lock().expect("dated imagery");
        let chosen = self.dimension.choose(at).map(|c| c.index);
        match chosen {
            Some(index) if index != *drawn => {
                let generation = self.switch.switch_to(Arc::clone(&self.vintages[index]));
                *drawn = index;
                Dated::Switched {
                    now: self.acquisition(index, at),
                    generation,
                }
            }
            _ => Dated::Kept(self.acquisition(*drawn, at)),
        }
    }

    fn acquisition(&self, index: usize, at: f64) -> Acquisition {
        let vintage = &self.dimension.vintages[index];
        let (period, basis) = vintage
            .matched()
            .unwrap_or((Period::instant(at), Basis::Published));
        Acquisition {
            index,
            label: vintage.label.clone(),
            period,
            basis,
            matched: self.dimension.choose(at).map(|c| c.index) == Some(index),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use tuile_catalogue::date::{Asked, Vintage};
    use tuile_catalogue::pick::{Pick, PickRule};
    use tuile_catalogue::time::parse_period;
    use tuile_core::fetch::Fetched;
    use tuile_core::raster::{ImageryCoord, RasterError, TilingScheme};

    /// A vintage's imagery, telling which it is by its bytes.
    struct Tagged(u8);

    #[async_trait::async_trait]
    impl ImageryProvider for Tagged {
        fn tiling_scheme(&self) -> TilingScheme {
            TilingScheme::web_mercator()
        }
        async fn fetch_tile_bytes(&self, _: ImageryCoord) -> Result<Fetched<Bytes>, RasterError> {
            Ok(Fetched::undated(Bytes::from(vec![self.0])))
        }
    }

    fn vintage(label: &str, published: &str, captured: Option<&str>) -> Vintage {
        Vintage {
            value: label.to_owned(),
            label: label.to_owned(),
            published: Some(parse_period(published).unwrap()),
            captured: captured.map(|c| parse_period(c).unwrap()),
            metadata: None,
        }
    }

    fn year(y: &str) -> f64 {
        parse_period(y).unwrap().start
    }

    fn served(imagery: &SwitchableImagery) -> u8 {
        let c = ImageryCoord {
            level: 0,
            x: 0,
            y: 0,
        };
        futures_executor::block_on(imagery.fetch_tile_bytes(c))
            .unwrap()
            .value[0]
    }

    fn dated() -> DatedImagery {
        let dimension = DateDimension {
            asked: Asked::Param("Layer".to_owned()),
            vintages: vec![
                vintage("2015", "2015", Some("2014")),
                vintage("2018", "2018", None),
                vintage("2021", "2021", Some("2020")),
            ],
            rule: PickRule {
                pick: Pick::LatestBefore,
                within: None,
            },
        };
        DatedImagery::new(dimension, year("2016"), |i| {
            Arc::new(Tagged(i as u8)) as Arc<dyn ImageryProvider>
        })
        .unwrap()
    }

    /// The globe is switched only when the date draws another vintage, and
    /// every switch is a new generation of the one imagery it holds.
    #[test]
    fn a_new_vintage_is_a_new_generation_and_the_same_one_is_kept() {
        let dated = dated();
        let imagery = dated.imagery();
        assert_eq!(served(&imagery), 0);
        let before = imagery.generation();
        assert!(matches!(dated.at(year("2017")), Dated::Kept(a) if a.index == 0 && a.matched));
        assert_eq!(imagery.generation(), before, "the same vintage: no switch");
        let Dated::Switched { now, generation } = dated.at(year("2022")) else {
            panic!("a switch")
        };
        assert_eq!(
            (now.index, now.label.as_str(), now.basis),
            (2, "2021", Basis::Captured)
        );
        assert_eq!(imagery.generation(), generation);
        assert!(generation > before);
        assert_eq!(served(&imagery), 2);
        let published = dated.at(year("2019"));
        assert_eq!(published.acquisition().basis, Basis::Published);
        assert_eq!(served(&imagery), 1);
    }

    /// A date no vintage answers keeps what is drawn, and says so.
    #[test]
    fn a_date_that_draws_nothing_keeps_the_ground() {
        let dated = dated();
        let imagery = dated.imagery();
        let before = imagery.generation();
        let Dated::Kept(kept) = dated.at(year("1990")) else {
            panic!("kept")
        };
        assert_eq!(kept.index, 0);
        assert!(!kept.matched);
        assert_eq!(imagery.generation(), before);
        assert_eq!(served(&imagery), 0);
    }
}
