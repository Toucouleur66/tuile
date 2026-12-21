// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! The map sources the viewer ships with: a catalogue document in the
//! repository (`sources/built-in.toml`), embedded when the viewer is built,
//! so the window, the terminal, the page and the handheld all start with
//! the same list and no configuration.
//!
//! A catalogue given at start (`--catalogue`) is laid over it: an entry of
//! the given one wins over the built-in entry of its id, and the built-in
//! entries it does not give follow ([`tuile_catalogue::Catalogue::over`]).
//! The configuration file's `[sources] built_in = "off"` leaves the built-in
//! out.
//!
//! The document is data like any catalogue: it names its providers and
//! datasets as entries, each with its licence, the attribution it requires
//! and the permissions its terms give, and never a credential's value: an
//! entry that needs one names it, and is listed greyed until the host
//! provides it.

use tuile_catalogue::Catalogue;

/// The built-in document, as embedded.
pub(crate) const DOCUMENT: &str = include_str!("../sources/built-in.toml");

/// Whether the built-in sources are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum BuiltIn {
    #[default]
    On,
    Off,
}

impl BuiltIn {
    /// The word the configuration file writes: `on` or `off`.
    pub(crate) fn parse(word: &str) -> Option<Self> {
        match word {
            "on" => Some(Self::On),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    /// The word for the configuration file.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
        }
    }
}

/// The built-in catalogue. Its entries are checked by the tests: one
/// refused here is a defect of the build, said in the log and left out.
pub(crate) fn catalogue() -> Option<Catalogue> {
    match Catalogue::read(DOCUMENT.as_bytes()) {
        Ok(loaded) => {
            for refusal in &loaded.refusals {
                tracing::warn!("built-in source refused: {refusal}");
            }
            Some(loaded.catalogue)
        }
        Err(error) => {
            tracing::warn!("the built-in sources: {error}");
            None
        }
    }
}

/// The catalogue a session lists: `given` over the built-in one, the
/// built-in alone, or `given` alone when the built-in is off.
pub(crate) fn with_built_in(given: Option<Catalogue>, built_in: BuiltIn) -> Option<Catalogue> {
    let ours = match built_in {
        BuiltIn::On => catalogue(),
        BuiltIn::Off => None,
    };
    match (given, ours) {
        (Some(given), Some(ours)) => Some(given.over(&ours)),
        (given, ours) => given.or(ours),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tuile_catalogue::entry::Carried;

    fn read() -> tuile_catalogue::document::Loaded {
        Catalogue::read(DOCUMENT.as_bytes()).expect("the built-in document reads")
    }

    /// Every entry of the built-in document checks: none is refused.
    #[test]
    fn every_built_in_entry_validates() {
        let loaded = read();
        assert_eq!(loaded.refusals, [], "{:?}", loaded.refusals);
        assert!(!loaded.catalogue.sources().is_empty());
    }

    /// Ids are unique, and the ones a scene may already name are still
    /// there: an id once shipped is never renamed.
    #[test]
    fn built_in_ids_are_unique_and_stable() {
        let catalogue = read().catalogue;
        let ids: Vec<&str> = catalogue.sources().iter().map(|s| s.id.as_str()).collect();
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), ids.len(), "{ids:?}");
        for shipped in SHIPPED {
            assert!(ids.contains(shipped), "{shipped} was shipped and is gone");
        }
    }

    /// The ids shipped so far: an entry may be added, never renamed.
    const SHIPPED: &[&str] = &[
        "fr.ign.ortho",
        "fr.ign.plan",
        "ch.swisstopo.swissimage",
        "ch.swisstopo.pixelkarte-farbe",
        "at.basemap.orthofoto",
        "at.basemap.karte",
        "de.bkg.topplusopen",
        "no.kartverket.topo",
        "us.usgs.imagery",
        "org.openstreetmap.standard",
        "ion.world-terrain",
        "ion.arcticdem",
        "ion.world-bathymetry",
        "ion.japan-regional-terrain",
        "ion.pamap-terrain",
        "ion.sentinel-2",
        "ion.bing-aerial",
        "ion.bing-aerial-labels",
        "ion.bing-road",
        "ion.bing-labels",
        "ion.google-2d-satellite",
        "ion.google-2d-satellite-labels",
        "ion.google-2d-roadmap",
        "ion.google-2d-contour",
        "ion.google-2d-labels",
        "ion.azure-aerial",
        "ion.azure-roads",
        "ion.azure-labels",
        "ion.blue-marble",
        "ion.earth-at-night",
        "ion.natural-earth-ii",
        "ion.washington-dc-2017",
        "ion.google-photorealistic",
        "ion.osm-buildings",
        "ion.osm-buildings-bathymetry",
        "ion.moon",
        "ion.mars",
        "ion.japan-plateau",
        "ion.new-york-buildings",
        "ion.melbourne-photogrammetry",
        "ion.melbourne-point-cloud",
        "ion.montreal-point-cloud",
        "ion.aerometrex-denver",
        "ion.aerometrex-san-francisco",
        "ion.nearmap-boston",
        "ion.vexcel-sydney",
        "ion.vricon-washington-dc",
        "ion.vricon-washington-state",
    ];

    /// Every entry of the asset service is read by the connector this
    /// application has, with the service's token by its name; one under
    /// a trial, an evaluation or a preview says so in its name and forbids
    /// commercial use; one of another body is listed, never drawn on the
    /// Earth.
    #[test]
    fn asset_service_entries_carry_their_terms() {
        use tuile_catalogue::entry::{Need, Permission, Reader};
        for source in read().catalogue.sources() {
            let Reader::Connector { name, .. } = &source.reader else {
                continue;
            };
            assert_eq!(name, tuile_cesium_ion::CONNECTOR, "{}", source.id);
            let credential = source.credential.as_ref().expect("a credential");
            assert_eq!(credential.name, tuile_cesium_ion::TOKEN_VARIABLE);
            let restricted = ["trial", "evaluation", "preview"]
                .iter()
                .any(|word| source.name.contains(word));
            if restricted {
                assert_eq!(
                    source.permissions.may_use_commercially,
                    Permission::No,
                    "{}",
                    source.id
                );
            }
        }
        let catalogue = read().catalogue;
        for id in ["ion.moon", "ion.mars"] {
            let needs = catalogue.get(id).expect(id).needs();
            assert!(
                needs.iter().any(|n| matches!(n, Need::Body(_))),
                "{id}: {needs:?}"
            );
        }
    }

    /// A shared volunteer tile service may be read a little ahead for the
    /// session, never kept beyond its responses' own cache headers.
    #[test]
    fn a_shared_tile_service_is_never_stored() {
        use tuile_catalogue::entry::Permission;
        let shared = read()
            .catalogue
            .get("org.openstreetmap.standard")
            .cloned()
            .expect("listed");
        assert_eq!(shared.permissions.may_store, Permission::No);
        assert_eq!(shared.permissions.may_prefetch, Permission::Yes);
        assert_eq!(shared.attribution, "© OpenStreetMap contributors");
    }

    /// No built-in entry carries its credential in the query: a key in a
    /// URL is written in every log that prints one.
    #[test]
    fn no_built_in_entry_carries_a_query_credential() {
        for source in read().catalogue.sources() {
            if let Some(credential) = &source.credential {
                assert!(
                    !matches!(credential.carried, Carried::Query(_)),
                    "{}",
                    source.id
                );
            }
        }
    }

    /// The copy built into the binary is the file in the repository.
    #[test]
    fn the_embedded_copy_is_the_file() {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("sources/built-in.toml");
        let on_disk = std::fs::read_to_string(file).expect("the file");
        assert_eq!(DOCUMENT, on_disk);
    }

    /// A given catalogue wins by id; the built-in fills in the rest; off,
    /// only the given one is listed.
    #[test]
    fn a_given_catalogue_is_laid_over_the_built_in() {
        let built_in = read().catalogue;
        let first = &built_in.sources()[0];
        let text = format!(
            "schema_version = 1\n[[source]]\nid = \"{}\"\nname = \"Mine\"\nkind = \"imagery\"\n\
             reader = \"tile-template\"\ntemplate = \"https://t.example.org/{{z}}/{{x}}/{{y}}\"\n\
             crs = 3857\nlicence = \"CC0-1.0\"\nattribution = \"Mine\"\n",
            first.id
        );
        let given = Catalogue::read(text.as_bytes()).expect("given").catalogue;
        let merged = with_built_in(Some(given.clone()), BuiltIn::On).expect("merged");
        assert_eq!(merged.get(&first.id).expect("kept").name, "Mine");
        assert_eq!(merged.sources().len(), built_in.sources().len());
        let alone = with_built_in(Some(given), BuiltIn::Off).expect("given alone");
        assert_eq!(alone.sources().len(), 1);
        assert!(with_built_in(None, BuiltIn::Off).is_none());
        assert_eq!(
            with_built_in(None, BuiltIn::On)
                .expect("built-in")
                .sources()
                .len(),
            built_in.sources().len()
        );
    }
}
