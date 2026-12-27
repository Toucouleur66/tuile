// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! What heights are measured from, said once for the whole workspace, and
//! how heights above it are made heights above the WGS84 ellipsoid.
//!
//! A [`VerticalDatum`] is one of three things:
//!
//! - **ellipsoidal**: heights above the WGS84 ellipsoid, nothing to add;
//! - **a global geoid** ([`GlobalGeoid`]): EGM96, which this crate computes
//!   ([`WorldGeoid`]) when no grid of it is given, or EGM2008, which it
//!   does not compute and reads from a grid;
//! - **grid-defined**: a datum designated by its EPSG code whose only
//!   definition here is "ellipsoidal height = stated height +
//!   grid(lon, lat)", the grid named by whoever states the datum. No datum
//!   of this kind is built in: the grid is data.
//!
//! An EPSG vertical code maps onto it through a small table
//! ([`VerticalDatum::from_epsg`]); a code outside it is refused, naming the
//! code. A datum and the grid it is given are checked together
//! ([`VerticalDatum::check_grid`]): a grid-defined datum or EGM2008 without
//! a grid is refused, and so is a grid beside ellipsoidal heights.
//!
//! [`ToEllipsoidal`] is the conversion, in `f64`. The grid is read through
//! [`HeightOffsets`], which a reader implements (bilinear between its
//! samples is the reader's: a raster reader keeps its samples behind its
//! own bounded cache); a place where the grid has no value is refused
//! ([`DatumError::NoOffset`]) — never a zero, since a missing geoid is a
//! step of tens of metres in the ground.

use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

use crate::world::{WorldGeoid, EGM96_EPSG};

/// EPSG's code for heights above the EGM2008 geoid.
pub const EGM2008_EPSG: u32 = 3855;

/// A geoid model defined over the whole globe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GlobalGeoid {
    /// EGM96 ([`EGM96_EPSG`]): computed by this crate when no grid is given.
    Egm96,
    /// EGM2008 ([`EGM2008_EPSG`]): read from a grid of its undulations.
    Egm2008,
}

impl GlobalGeoid {
    /// The model's EPSG vertical code.
    pub const fn epsg(self) -> u32 {
        match self {
            Self::Egm96 => EGM96_EPSG,
            Self::Egm2008 => EGM2008_EPSG,
        }
    }

    /// The model's name as a description writes it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Egm96 => "egm96",
            Self::Egm2008 => "egm2008",
        }
    }
}

/// What heights are measured from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VerticalDatum {
    /// The WGS84 ellipsoid.
    Ellipsoidal,
    /// A global geoid model.
    Geoid(GlobalGeoid),
    /// A datum, by its EPSG vertical code, defined here by a grid of the
    /// height of its surface above the ellipsoid: "ellipsoidal height =
    /// stated height + grid(lon, lat)". The grid is always given beside it.
    GridDefined { epsg: u32 },
}

/// What a datum does with a grid given beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridUse {
    /// None is taken: a grid beside it is refused.
    Refused,
    /// One is read when given; without one, the crate computes the model.
    Optional,
    /// One is needed: without it, the datum is refused.
    Required,
}

/// The EPSG vertical codes honoured, and what each is.
///
/// The ellipsoidal entries are 3D geographic systems (4979, 4978, 4937)
/// and the 2D ones (4326, 4258) some files write in their vertical key for
/// heights above the ellipsoid. 5720 is a national levelling datum whose
/// published quasi-geoid grid is the only way here to its ellipsoidal
/// heights: grid-defined, the grid given by the description.
pub const EPSG_TABLE: [(u32, VerticalDatum); 8] = [
    (4979, VerticalDatum::Ellipsoidal),
    (4978, VerticalDatum::Ellipsoidal),
    (4937, VerticalDatum::Ellipsoidal),
    (4326, VerticalDatum::Ellipsoidal),
    (4258, VerticalDatum::Ellipsoidal),
    (EGM96_EPSG, VerticalDatum::Geoid(GlobalGeoid::Egm96)),
    (EGM2008_EPSG, VerticalDatum::Geoid(GlobalGeoid::Egm2008)),
    (5720, VerticalDatum::GridDefined { epsg: 5720 }),
];

/// Why a datum, a grid or a height was refused.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum DatumError {
    #[error("vertical reference EPSG:{code} is not one that can be honoured (known: {known})", known = known_codes())]
    UnknownEpsg { code: u32 },
    #[error(
        "vertical datum {name:?} is not known: \"ellipsoidal\", \"egm96\", \"egm2008\" or \
         \"EPSG:<code>\""
    )]
    UnknownName { name: String },
    #[error(
        "heights above {datum} need a grid of its offsets above the ellipsoid, and none is \
         given: heights are never written off by a geoid in silence"
    )]
    GridRequired { datum: VerticalDatum },
    #[error("heights above {datum} take no grid, and one is given")]
    GridNotTaken { datum: VerticalDatum },
    #[error(
        "the file states heights above {stated}, the description above {described}: heights \
         are never reinterpreted"
    )]
    Disagree {
        stated: VerticalDatum,
        described: VerticalDatum,
    },
    #[error(
        "the vertical grid has no offset at lon {lon:.6}, lat {lat:.6}: the place is outside \
         it or beside a sample with no value"
    )]
    NoOffset { lon: f64, lat: f64 },
    #[error("reading the vertical grid: {0}")]
    Read(String),
}

fn known_codes() -> String {
    EPSG_TABLE
        .iter()
        .map(|(code, _)| code.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

impl VerticalDatum {
    /// The datum an EPSG vertical code designates, from [`EPSG_TABLE`].
    pub fn from_epsg(code: u32) -> Result<Self, DatumError> {
        EPSG_TABLE
            .iter()
            .find(|(c, _)| *c == code)
            .map(|(_, datum)| *datum)
            .ok_or(DatumError::UnknownEpsg { code })
    }

    /// The datum's EPSG vertical code; none for the ellipsoid, which the
    /// table reaches by several.
    pub const fn epsg(self) -> Option<u32> {
        match self {
            Self::Ellipsoidal => None,
            Self::Geoid(model) => Some(model.epsg()),
            Self::GridDefined { epsg } => Some(epsg),
        }
    }

    /// What the datum does with a grid given beside it.
    pub const fn grid_use(self) -> GridUse {
        match self {
            Self::Ellipsoidal => GridUse::Refused,
            Self::Geoid(GlobalGeoid::Egm96) => GridUse::Optional,
            Self::Geoid(GlobalGeoid::Egm2008) | Self::GridDefined { .. } => GridUse::Required,
        }
    }

    /// `grid` held to [`Self::grid_use`]: given back when it may be read,
    /// refused when it must be there and is not, or must not and is.
    pub fn check_grid<G>(self, grid: Option<G>) -> Result<Option<G>, DatumError> {
        match (self.grid_use(), grid) {
            (GridUse::Refused, Some(_)) => Err(DatumError::GridNotTaken { datum: self }),
            (GridUse::Required, None) => Err(DatumError::GridRequired { datum: self }),
            (_, grid) => Ok(grid),
        }
    }

    /// A file's statement held to this description: the same datum, or a
    /// refusal naming both.
    pub fn check_stated(self, stated: VerticalDatum) -> Result<(), DatumError> {
        if stated == self {
            Ok(())
        } else {
            Err(DatumError::Disagree {
                stated,
                described: self,
            })
        }
    }

    /// The conversion of heights above this datum to heights above the
    /// ellipsoid, reading `grid` where one is given ([`Self::check_grid`]).
    pub fn to_ellipsoidal<G: HeightOffsets>(
        self,
        grid: Option<G>,
    ) -> Result<ToEllipsoidal<G>, DatumError> {
        Ok(match self.check_grid(grid)? {
            Some(grid) => ToEllipsoidal::Grid(grid),
            None if self == Self::Ellipsoidal => ToEllipsoidal::Identity,
            None => ToEllipsoidal::World(WorldGeoid::new()),
        })
    }
}

impl fmt::Display for VerticalDatum {
    /// The text [`FromStr`] reads back.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Ellipsoidal => f.write_str("ellipsoidal"),
            Self::Geoid(model) => f.write_str(model.name()),
            Self::GridDefined { epsg } => write!(f, "EPSG:{epsg}"),
        }
    }
}

impl FromStr for VerticalDatum {
    type Err = DatumError;

    /// `ellipsoidal`, `egm96`, `egm2008`, or `EPSG:<code>` read through
    /// [`Self::from_epsg`].
    fn from_str(text: &str) -> Result<Self, DatumError> {
        let unknown = || DatumError::UnknownName {
            name: text.to_owned(),
        };
        match text {
            "ellipsoidal" => Ok(Self::Ellipsoidal),
            "egm96" => Ok(Self::Geoid(GlobalGeoid::Egm96)),
            "egm2008" => Ok(Self::Geoid(GlobalGeoid::Egm2008)),
            _ => {
                let code = text.strip_prefix("EPSG:").ok_or_else(unknown)?;
                Self::from_epsg(code.parse().map_err(|_| unknown())?)
            }
        }
    }
}

/// A grid of the height of a datum's surface above the ellipsoid, read at
/// a place: what a grid reader implements.
pub trait HeightOffsets: Send + Sync {
    /// The surface's height above the ellipsoid at a point (degrees),
    /// metres; `None` where the grid has no value (outside it, or beside a
    /// sample with none).
    fn height_offset(&self, lon_deg: f64, lat_deg: f64) -> Result<Option<f64>, DatumError>;
}

impl<T: HeightOffsets + ?Sized> HeightOffsets for Arc<T> {
    fn height_offset(&self, lon_deg: f64, lat_deg: f64) -> Result<Option<f64>, DatumError> {
        (**self).height_offset(lon_deg, lat_deg)
    }
}

impl HeightOffsets for crate::OffsetGrid {
    fn height_offset(&self, lon_deg: f64, lat_deg: f64) -> Result<Option<f64>, DatumError> {
        Ok(self.offset(lon_deg, lat_deg))
    }
}

/// Heights above a datum made heights above the ellipsoid
/// ([`VerticalDatum::to_ellipsoidal`]).
#[derive(Debug)]
pub enum ToEllipsoidal<G> {
    /// Ellipsoidal heights: given back unchanged.
    Identity,
    /// EGM96 computed by this crate.
    World(WorldGeoid),
    /// The grid given beside the datum.
    Grid(G),
}

impl<G: HeightOffsets> ToEllipsoidal<G> {
    /// The datum's surface above the ellipsoid at a point (degrees),
    /// metres; refused where a grid has no value.
    pub fn offset(&self, lon_deg: f64, lat_deg: f64) -> Result<f64, DatumError> {
        match self {
            Self::Identity => Ok(0.0),
            Self::World(world) => Ok(world.undulation(lon_deg, lat_deg)),
            Self::Grid(grid) => grid
                .height_offset(lon_deg, lat_deg)?
                .ok_or(DatumError::NoOffset {
                    lon: lon_deg,
                    lat: lat_deg,
                }),
        }
    }

    /// A height above the datum made a height above the ellipsoid.
    pub fn ellipsoidal(&self, lon_deg: f64, lat_deg: f64, height: f64) -> Result<f64, DatumError> {
        match self {
            Self::Identity => Ok(height),
            _ => Ok(height + self.offset(lon_deg, lat_deg)?),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grid that answers a plane inside a box and nothing outside it,
    /// and nothing at one place: what a reader with a hole gives.
    struct Plane;

    const HOLE: (f64, f64) = (4.0, 46.0);

    impl HeightOffsets for Plane {
        fn height_offset(&self, lon: f64, lat: f64) -> Result<Option<f64>, DatumError> {
            let inside = (2.0..=6.0).contains(&lon) && (44.0..=47.0).contains(&lat);
            Ok((inside && (lon, lat) != HOLE).then_some(40.0 + 0.5 * lon + 0.25 * lat))
        }
    }

    /// Every entry of the table reads back from its code and from its text,
    /// and the text of each datum reads back to it.
    #[test]
    fn the_table_and_the_text_read_back() {
        for (code, datum) in EPSG_TABLE {
            assert_eq!(VerticalDatum::from_epsg(code), Ok(datum), "{code}");
            assert_eq!(format!("EPSG:{code}").parse(), Ok(datum), "{code}");
            assert_eq!(datum.to_string().parse(), Ok(datum), "{datum}");
        }
        assert_eq!(
            "egm2008".parse(),
            Ok(VerticalDatum::Geoid(GlobalGeoid::Egm2008))
        );
        assert_eq!(
            VerticalDatum::from_epsg(5720).map(VerticalDatum::grid_use),
            Ok(GridUse::Required)
        );
        assert_eq!(VerticalDatum::GridDefined { epsg: 5720 }.epsg(), Some(5720));
    }

    /// A code outside the table is refused naming it; a text that is no
    /// datum, naming the text.
    #[test]
    fn an_unknown_code_or_name_is_refused_by_name() {
        let e = VerticalDatum::from_epsg(5703).expect_err("unknown");
        assert_eq!(e, DatumError::UnknownEpsg { code: 5703 });
        assert!(e.to_string().contains("EPSG:5703"), "{e}");
        assert_eq!(
            "EPSG:5703".parse::<VerticalDatum>(),
            Err(DatumError::UnknownEpsg { code: 5703 })
        );
        for text in [
            "mean sea level",
            "EPSG:",
            "EPSG:x",
            "epsg:5720",
            "Ellipsoidal",
        ] {
            assert_eq!(
                text.parse::<VerticalDatum>(),
                Err(DatumError::UnknownName {
                    name: text.to_owned()
                }),
                "{text}"
            );
        }
    }

    /// The grid held to the datum: required, optional, refused.
    #[test]
    fn a_grid_is_held_to_its_datum() {
        let grid_defined = VerticalDatum::GridDefined { epsg: 5720 };
        let egm2008 = VerticalDatum::Geoid(GlobalGeoid::Egm2008);
        let egm96 = VerticalDatum::Geoid(GlobalGeoid::Egm96);
        for datum in [grid_defined, egm2008] {
            assert_eq!(
                datum.to_ellipsoidal::<Plane>(None).map(|_| ()),
                Err(DatumError::GridRequired { datum })
            );
            assert!(matches!(
                datum.to_ellipsoidal(Some(Plane)),
                Ok(ToEllipsoidal::Grid(_))
            ));
        }
        assert_eq!(
            VerticalDatum::Ellipsoidal
                .to_ellipsoidal(Some(Plane))
                .map(|_| ()),
            Err(DatumError::GridNotTaken {
                datum: VerticalDatum::Ellipsoidal
            })
        );
        assert!(matches!(
            VerticalDatum::Ellipsoidal.to_ellipsoidal::<Plane>(None),
            Ok(ToEllipsoidal::Identity)
        ));
        assert!(matches!(
            egm96.to_ellipsoidal::<Plane>(None),
            Ok(ToEllipsoidal::World(_))
        ));
        assert!(matches!(
            egm96.to_ellipsoidal(Some(Plane)),
            Ok(ToEllipsoidal::Grid(_))
        ));
    }

    /// A file's statement and the description's must be the same datum.
    #[test]
    fn a_stated_datum_other_than_the_described_one_is_refused_by_name() {
        let described = VerticalDatum::GridDefined { epsg: 5720 };
        assert_eq!(described.check_stated(described), Ok(()));
        let stated = VerticalDatum::Geoid(GlobalGeoid::Egm2008);
        let e = described.check_stated(stated).expect_err("disagree");
        assert_eq!(e, DatumError::Disagree { stated, described });
        let text = e.to_string();
        assert!(
            text.contains("egm2008") && text.contains("EPSG:5720"),
            "{text}"
        );
    }

    /// Through a grid: the stated height plus the grid's offset; where the
    /// grid has none, a refusal naming the place — never the height
    /// unchanged.
    #[test]
    fn a_grid_adds_its_offset_and_refuses_where_it_has_none() {
        let to = VerticalDatum::GridDefined { epsg: 5720 }
            .to_ellipsoidal(Some(Plane))
            .expect("grid");
        let (lon, lat) = (3.3, 45.7);
        let offset = 40.0 + 0.5 * lon + 0.25 * lat;
        assert_eq!(to.ellipsoidal(lon, lat, 812.25), Ok(812.25 + offset));
        for (lon, lat) in [HOLE, (1.9, 45.0), (4.0, 47.1)] {
            assert_eq!(
                to.ellipsoidal(lon, lat, 100.0),
                Err(DatumError::NoOffset { lon, lat }),
                "{lon}, {lat}"
            );
        }
    }

    /// Ellipsoidal heights come back to the bit; EGM96 with no grid adds
    /// the computed geoid.
    #[test]
    fn ellipsoidal_heights_are_unchanged_and_egm96_is_computed() {
        let flat = VerticalDatum::Ellipsoidal
            .to_ellipsoidal::<Plane>(None)
            .expect("flat");
        for h in [-0.0, 0.1, 8848.86, -430.5] {
            assert_eq!(
                flat.ellipsoidal(6.0, 45.0, h).map(f64::to_bits),
                Ok(h.to_bits())
            );
        }
        let world = VerticalDatum::Geoid(GlobalGeoid::Egm96)
            .to_ellipsoidal::<Plane>(None)
            .expect("world");
        let n = WorldGeoid::new().undulation(0.0, 0.0);
        assert_eq!(world.ellipsoidal(0.0, 0.0, 100.0), Ok(100.0 + n));
        // About 17 m off the Gulf of Guinea (NGA's test value nearby: 17.329 m).
        assert!((n - 17.2).abs() < 0.5, "{n}");
    }
}
